# Loops How-To: Three Examples, Step by Step

A loop gives an agent a **goal** and lets it work until the goal is met. Without a loop, an
agent stops when it says that it is done. In a loop, something else decides that: a command
of yours, such as your tests, or a second look by a model. If the goal is not met, the agent
is told what is missing and goes on.

This guide shows how to start, follow, stop and configure loops. Its three examples can be
run as they are:

| Example | Shows | Ends when |
| --- | --- | --- |
| [1. Fix the tests](#example-1-fix-the-tests) | The setup dialog, a verify command, a protected file | `sh test.sh` passes |
| [2. Write the README](#example-2-write-the-readme) | One command, the goal check, pausing and resuming | The goal check finds the goal met |
| [3. Tidy up, with limits](#example-3-tidy-up-with-limits) | Few tools, a small budget, checkpoints, rolling back | The budget is used up |

**New to loops?** Do [Setup](#setup) and then [Example 1](#example-1-fix-the-tests).

- [How a loop works](#how-a-loop-works)
- [Setup](#setup)
- Examples [1](#example-1-fix-the-tests), [2](#example-2-write-the-readme) and
  [3](#example-3-tidy-up-with-limits)
- [Write a good goal](#write-a-good-goal)
- [Follow, pause, stop and resume](#follow-pause-stop-and-resume)
- [Configure loops](#configure-loops)
- [Troubleshooting](#troubleshooting)

[Loop Programming](loopprogramming.md) is the full reference: every field, status and event.

---

## How a loop works

```text
goal --> the agent works --> it says it is done --> is the goal met? --yes--> completed
              ^                                            |
              +------------ no: what is missing -----------+
```

**Who decides that the goal is met:**

| You give | Then |
| --- | --- |
| A verify command | It runs each time the agent says that it is done. Exit code 0 ends the loop. Otherwise the agent gets what the command printed |
| No verify command | One more model call, the **goal check**, reads what the agent did and says whether the goal is met, and why |

**What else ends or pauses a loop:**

| What happens | The loop is |
| --- | --- |
| Its steps or tokens are used up | ended: `budget_exhausted` |
| You press `Esc` or type `/loop stop` | ended: `interrupted` |
| Something fails that cannot be repaired | ended: `error` |
| You press `Deny` for an edit or a command, or do not answer for 2 minutes | ended: `error` |
| You type `/loop pause`, or close codemason | paused |
| The goal check says "not met" too often, or does not work | paused |

One **step** is one answer of the model, mostly with a tool call in it. A loop is not a way
around your permissions: the agent asks before it edits files or runs commands, as in any
other session. Simple commands, such as `ls`, `cp` and `mv`, run without a question.

---

## Setup

### 1. Get codemason ready

You need a provider with a model. If codemason already answers your prompts, you have both.
Otherwise start with [QUICKSTART.md](../../QUICKSTART.md).

### 2. Make the practice project

The examples use a very small shop, so that you can run them without a risk to your own code.
It needs `sh` and `git`. Make an empty folder `shop`, open a terminal in it, and paste this:

```sh
git init --quiet
mkdir old

cat > price.sh <<'END'
#!/bin/sh
# Prints the price of an order in cents: sh price.sh <price of one> <how many>
echo $(($1 + $2))
END

cat > test.sh <<'END'
#!/bin/sh
# Compares what price.sh prints with what it should print.
check() {
    got=$(sh price.sh "$1" "$2")
    if [ "$got" = "$3" ]; then
        echo "ok: $2 at $1 cost $3"
    else
        echo "FAIL: $2 at $1 should cost $3, got $got"
        failed=1
    fi
}
check 250 4 1000
# 10 or more are 10% cheaper.
check 100 10 900
exit ${failed:-0}
END

cat > report.sh <<'END'
#!/bin/sh
# Prints the price of an order and the tax in it.
total=$(sh price.sh "$1" "$2")
echo "total $total, tax $(sh old/tax.sh "$total")"
END

echo 'echo $(($1 * 20 / 100))' > old/tax.sh
echo 'echo $(($1 + $1))' > old/price-v1.sh
echo 'echo $(($1 * 2))' > old/price-v2.sh
```

Try it:

```sh
sh test.sh
```

Both checks fail: `price.sh` adds where it should multiply, and it knows no discount. That is
the work for the first loop.

Commit the files, so that you can always get back to this point:

```sh
git add . && git commit -m "Practice project"
```

Now start codemason in this folder.

The pictures below come from runs of these examples. The answers of the model in them were
written beforehand, so yours will use other words and perhaps more steps. Everything else,
such as the edits, the commands and the checks, really ran.

---

## Example 1: Fix the tests

The best kind of loop: a command can tell whether the goal is met. The loop also protects the
tests, because the easiest way to a passing test is to change the test.

**1. Open the setup.** Type `/loop` in the prompt and press `Enter`. Choose the agent and fill in four fields:

| Field | Type this | Why |
| --- | --- | --- |
| The list of agents | `general` | It can edit files and run commands |
| `goal` | `Every check in test.sh passes` | What must be true at the end |
| `verify cmd` | `sh test.sh` | It decides whether the goal is met |
| `read-only` | `test.sh` | The agent may read the tests, but not change them |
| `max steps` | `20` | Enough for this, and a limit if it gets stuck |

`Tab` goes to the next field. `max steps` already holds a number, usually 512: select it with
`Ctrl+A`, then type yours. Leave the other fields as they are.

![The /loop setup dialog with the goal, the verify command sh test.sh, test.sh as read-only and 20 as max steps](images/loops/tests-1-setup.png)

**2. Start it.** Press `Start`. The agent reads the files and wants to change `price.sh`.
codemason shows the change and asks. Press `Allow once`.

![The question Permission required for the edit of price.sh, with the changed line](images/loops/tests-2-permission.png)

**3. Watch it go on.** The agent says that it is done, but it has only repaired the
multiplication. The loop runs `sh test.sh`, which still fails, and hands the output back to the
agent. In this run the agent then tried to change the test. The loop refused, because
`test.sh` is read-only: that is the edit with `1 failed`. Then the agent adds the discount to
`price.sh`. Allow that edit too.

![The chat: the agent says that it is done, the verification gate failed with exit code 1, the edit of test.sh has failed, and price.sh is edited again](images/loops/tests-3-continues.png)

**4. See it on the map.** Open the `Session map` tab at any time. The card of the loop shows
the goal, what ends it, and the steps and tokens so far.

![The Session map with the card of the running loop: Done when sh test.sh passes, and the steps so far](images/loops/tests-4-map.png)

**5. Keep the result or not.** This time `sh test.sh` passes and the loop ends. codemason lists what the loop changed and asks whether
to put it all back. Press `Keep changes`, or `Esc`.

![The question Roll back the loop's changes? with price.sh as the only changed file](images/loops/tests-5-rollback-offer.png)

The chat says how the loop ended, after how many steps, and what the verify command said.

![The chat says that the goal loop completed and that the verification command passed](images/loops/tests-6-completed.png)

**Try it in your project:** use your own test command as the `verify cmd`, such as
`cargo test`, `npm test` or `pytest`, and your test folder as `read-only`, such as `tests/**`.

---

## Example 2: Write the README

Some goals have no command that can test them. Then leave the verify command out, and a second
model call checks the goal. This example needs the repaired `price.sh` from Example 1.

**1. Start it with one command.** Paste this into the prompt and press `Enter`:

```text
/loop general --max-steps 30 README.md explains how to call price.sh and has an example without and one with a discount; each example was run and shows its real output
```

The first word after `/loop` is the agent. Everything else that is not a flag is the goal. The
goal says what the check should look for: "was run", not only "is there".

![The prompt with the /loop command](images/loops/readme-1-command.png)

**2. Let the check do its work.** Allow the new file. The agent says that it is done, but it has
guessed the output of the examples. The goal check sees that nothing was run, says so, and
the agent goes on.

![The chat with the notice: Goal not met, check 1 of 10, the examples were not run. Continuing.](images/loops/readme-2-not-met.png)

**3. Pause it.** Type `/loop pause`. The loop pauses after its current step. The status line then
says `/resume to continue`, but that command goes on without the loop: use `/loop resume`. You can now close
codemason, or use the session for something else, and come back tomorrow. Open the
`Session map` tab: the card says `Loop paused` and why, and has a `Resume` button.

![The Session map with the card Loop paused, paused by you, and its Resume button](images/loops/readme-3-paused.png)

**4. Ask how it stands.** Type `/loop status` in the chat. It shows the goal, the steps, the
tokens and what the last check said.

![The report of /loop status: the goal, paused by you, the steps, the tokens and the last check](images/loops/readme-4-status.png)

**5. Go on.** Press `Resume` on the card, or type `/loop resume`. The agent runs both examples,
corrects the README, and says that it is done. Allow the commands and the edit. Now the check
agrees, and the loop ends. Press `Keep changes`. The reason of the check is in the chat.

![The chat says that the goal loop completed, with the reason of the goal check](images/loops/readme-5-completed.png)

**6. Clear the card.** The map keeps the card of an ended loop until you press `Acknowledged`,
so you also see it when the loop ended while you were away.

![The Session map with the card Loop finished: goal reached, and its button Acknowledged](images/loops/readme-6-finished.png)

---

## Example 3: Tidy up, with limits

This loop deletes files, so it gets tight limits: three tools, three steps, and a question
before each deletion. The folder `old/` has three scripts. `report.sh` still needs one of them.

**1. Set the limits.** Type `/loop` and fill in. Replace the number in `max steps` with
`Ctrl+A` again:

| Field | Type this | Why |
| --- | --- | --- |
| The list of agents | `general` | It can delete files |
| `goal` | `Every script in old/ is called by another script` | The unused ones have to go |
| `read-only` | `price.sh, test.sh, report.sh` | Only `old/` is up for change |
| `tools` | `Read, Grep, rm` | It can read, search and delete a file, but not edit one or run a command |
| `max steps` | `3` | Far too few on purpose, to show what happens then |
| `cost limit` | `100000` | At most this many tokens, input and output together |

Leave `checkpoints` on.

![The /loop setup dialog with the goal, three read-only files, three tools, 3 steps, a cost limit and checkpoints on](images/loops/tidy-1-setup.png)

**2. Decide on each deletion.** The agent searches for who calls what, and wants to delete
`old/price-v1.sh`. With `checkpoints` on, a loop always asks before it uses the `rm` tool, also
if you have a rule that allows it. No answer within 120 seconds counts as "no". Press
`Allow once`, and again for `old/price-v2.sh`.

![The question Permission required before old/price-v1.sh is deleted](images/loops/tidy-2-checkpoint.png)

**3. See the budget run out.** Three steps are used up before the agent could say that it is
done. (An agent that deletes both files in one step can finish in time.) The loop ends and offers to roll back. Both files are listed.

![The question Roll back the loop's changes? after budget_exhausted, with the two deleted files](images/loops/tidy-3-budget.png)

**4. Roll back.** Press `Roll back`, or `Enter`. Both files are back, as `ls old` shows.

![The chat after the rollback](images/loops/tidy-4-rolled-back.png)

> **Rolling back does not cover every shell command.** codemason copies your files right before
> the loop first uses a file tool, such as `Write`, `Edit` or `rm`. What a loop changed with
> `Bash` before that, or with `Bash` alone, does not come back, and the offer says "0 files".
> So commit before you start a loop that may use `Bash`
> ([#414](https://github.com/thawkins/codemason/issues/414)).

**5. Or go on instead.** If you like what the loop has done, press `Keep changes` in step 3, and
then `Resume` on its card. A loop that used up its budget gets the same budget again. A later
rollback then goes back to this point only, not to the start.

![The Session map with the card Loop finished: budget used up, with the buttons Resume and Acknowledged](images/loops/tidy-5-resume.png)

---

## Write a good goal

A goal says what is true at the end, not what to do.

| Instead of | Write | Verify command |
| --- | --- | --- |
| Improve the tests | Every test passes and none is skipped | `npm test` |
| Clean up the docs | Every file in `docs/` is linked from `docs/INDEX.md` | `python check_index.py` |
| Look at the error handling | `REPORT.md` lists each place in `src/` that ignores an error, with file and line | none |

1. **Use a verify command if there is one.** It is free, and it does not guess. It runs in the
   folder of the session, may take 10 minutes, and runs without asking, because you typed it.
2. **Try the verify command first.** If it passes before the work is done, the loop ends too
   early.
3. **Without one, name the proof.** The goal check only reads what the agent did. "Each example
   was run" can be seen there; "the text is good" cannot.
4. **Protect what must not change.** Put tests and specs into `read-only`.
5. **Give it a budget.** Start with 20 to 50 steps. You can resume it if that was too few.

`scope` and `read-only` take patterns with commas between them, such as `src/**, docs/*.md`.
A loop without a `scope` stays in the folder of its session. With one, its file tools
also refuse to read a path outside it, so use `read-only` if the agent should see the rest.

---

## Follow, pause, stop and resume

| You want to | Do this |
| --- | --- |
| Start with the dialog | `/loop` |
| Start at once | `/loop <agent> <goal>`, with `--max-steps N`, `--cost-limit N` or `--timeout N` if you want |
| See how it stands | `/loop status`, or the `Session map` tab |
| Pause it | `/loop pause` |
| End it | `/loop stop`, or `Esc` |
| Go on | `/loop resume`, or `Resume` on the map |
| See all options | `/loop help` |

- `pause`, `stop` and `status` work while the agent works.
- A loop never goes on by itself. After a restart it is paused and waits for you.
- While a loop is paused, its session is a normal one, and the limits of the loop do not apply
  to what you do there.
- A session has one loop at a time. Loops in different sessions can run side by side, but give
  them different folders, or they get in each other's way.
- If files changed while the loop was paused, or since it ended, rolling back would undo that
  too. codemason lists those files and asks again.

---

## Configure loops

The dialog and the flags are for one loop. For defaults, add a `loop` section to **your own**
config file, `~/.config/codemason/codemason.json` on Linux. In the `codemason.json` of a
project the section is ignored, so that a project you downloaded cannot raise your limits.

```json
{
  "loop": {
    "max_steps": 100,
    "cost_limit": 5000000,
    "checkpoint_timeout_secs": 300,
    "judge": true,
    "judge_model": { "provider_id": "anthropic", "model_id": "claude-haiku-5-5" },
    "max_goal_checks": 5
  }
}
```

| Key | Without it | What it does |
| --- | --- | --- |
| `max_steps` | 512 | Steps of a loop that names no number |
| `cost_limit` | no limit | Tokens of a loop that names no number, input and output together. It is not an amount of money |
| `checkpoint_timeout_secs` | 120 | How long a question before a deletion waits. After that it counts as "no" |
| `judge` | `true` | `false` turns the goal check off: without a verify command, the loop then believes the agent |
| `judge_model` | the model of the session | The model of the goal check. A small one is cheaper. Its provider gets to read what the agent did |
| `max_goal_checks` | 10 | How often the check may say "not met" before the loop pauses and waits for you |

**Choose `cost_limit` with care.** Each step sends the whole conversation and the descriptions
of all tools again. With the built-in tools that is 50,000 tokens or more for each step, so
100,000 tokens end a loop after about two steps. Fewer `tools` make a step smaller.

A value for one loop wins over the config:

| Setting | In the dialog | As a flag |
| --- | --- | --- |
| Steps | `max steps` | `--max-steps 40` |
| Tokens | `cost limit` | `--cost-limit 2000000` |
| Time for an answer before a deletion | - | `--timeout 300` |
| Questions before deletions | `checkpoints` | - |

`checkpoints` and `error_retry_allowance` can stand in the config too, but this version does not
use them: checkpoints are on unless you turn them off in the dialog, and a loop ends when more
than 3 steps in a row have a failed tool call
([#412](https://github.com/thawkins/codemason/issues/412),
[#413](https://github.com/thawkins/codemason/issues/413)).

### Three setups to copy

**Careful.** For a loop that you watch:

```json
{ "loop": { "max_steps": 20, "cost_limit": 1500000, "max_goal_checks": 3 } }
```

**Long.** For a big task in a branch of its own. Questions before
deletions wait 30 minutes, all others still 2:

```json
{ "loop": { "max_steps": 300, "checkpoint_timeout_secs": 1800 } }
```

**Frugal.** Without goal checks. Always give a verify command with this one:

```json
{ "loop": { "max_steps": 15, "cost_limit": 1000000, "judge": false } }
```

### Let it run without you

A question about an edit or a command waits 2 minutes. No answer counts as `Deny`, and a
`Deny` there ends the loop with `error`. `Resume` goes on with it.

To let a loop work alone, allow in advance what it needs: press `Always allow` when it asks, or
write rules as in [Permissions](permissions.md).

With `checkpoints` on, some actions still ask, whatever you allowed:

- `rm`, `rmdir` and `shred`
- `git reset --hard`, `git push --force` and some other Git commands that lose work
- each commit, merge and clone with the Git tools of codemason
- `npm install`, `cargo install`, `yarn add` and `pnpm add`

The list does not know every such command. If you have allowed `git` or `pip`, then
`git clean` or `pip install` runs without a question.

---

## Troubleshooting

| What you see | Why | What to do |
| --- | --- | --- |
| `missing field: goal` | The goal is empty | Type one. The dialog keeps the rest |
| `loop: no model selected` or `no provider configured` | codemason has no model yet | `/provider`, then `/model` |
| `this session has a paused loop` | One loop per session | `/loop resume` or `/loop stop` first |
| The agent works without its usual role | There is no agent of that name, so codemason makes an empty one, without instructions | Stop it, and take a name from the list in the `/loop` dialog |
| `1 failed` in the chat, and `constraint violation` when you open it | The agent wanted to write to a `read-only` file | Nothing: it was refused, and the agent was told |
| The loop ended with `error` and `permission denied` | You pressed `Deny`, or a question about an edit or a command had no answer for 2 minutes | `Resume`, and allow it this time |
| `1 failed`, and `scope violation` when you open it | A file outside the `scope`, or a tool that is not in `tools` | If the agent needs it, stop the loop and start one with wider limits |
| The verify command fails, but works in your terminal | It runs in the folder of the session, without your shell aliases | Write the full command, such as `cd app && npm test` |
| It stops after a few steps with `budget_exhausted` | Too few steps or tokens. `--cost-limit 5` means 5 tokens | `Resume`, or start again with more |
| The check says "not met" again and again | The goal asks for something that cannot be seen in the work | Stop it, and name the proof in the goal |
| `workspace is not inside a git repository` | The folder has no Git repository, or one without a commit | Nothing has to be done, but a commit is the safest way back |
| Rolling back lists 0 files, but files have changed | They were changed by `Bash` only, which the copy does not cover | Use Git to get them back |
| Your `loop` settings do nothing | They are in the config of the project | Move them to your own config file |

## See also

- [Loop Programming](loopprogramming.md), the reference
- [`/loop`](slashcommands/loop.md), the command
- [Workflows](WORKFLOWS.md), for a process with several steps, agents and approvals
- [Initiatives](initiatives.md), for goals that take days
