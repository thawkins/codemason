# Session summary: loops and follow-ups (2026-12-30)

A handover for an agent that continues this work without the conversation. It describes the
state on 2026-12-30, 04:40 (UTC+7). Check anything that can have changed since: the pull
request, the open issues and `main`.

Read `AGENTS.md` and `AGENTS-LANGUAGE.md` first. They are the rules of the project; this file
adds only what they do not say.

---

## 1. Where it stands

| Item | State |
| --- | --- |
| `main` | `89d515af`, version 1.0.201, released |
| Open work | [#415](https://github.com/thawkins/codemason/pull/415), branch `claude/loop-leftovers`, base `main`. Its last code change is `f643c712`; this file came after it |
| CI of #415 | At `f643c712`: 9 of 14 checks passed, 5 still running, none failed. Adding this file started them again |
| Worktree of the branch | `.claude/worktrees/activity-retention` (the folder name is from older work) |
| Auto-fix | On for #415, in the session that opened it |
| Open issues | [#412](https://github.com/thawkins/codemason/issues/412), [#413](https://github.com/thawkins/codemason/issues/413), [#414](https://github.com/thawkins/codemason/issues/414) |

**Next step:** get #415 green and merged. The user says when to merge. After that, ask what
is next; section 4 has the candidates.

Local results for #415: 23,082 workspace tests passed and 31 were skipped. Clippy (also with the
`screenshots` feature), rustdoc, the dead-code lint and all guards passed.

---

## 2. What #415 contains

| Commit | What it does |
| --- | --- |
| `a1a6bc99` | Refuses the second of two loops started at once in one session; does not pause another process's loop after the computer slept; says `Continuing.` only if the loop goes on |
| `a2f0144d` | Session map: a card with two buttons is higher, so its last line is not cut off |
| `4c544a75` | Corrections from a review: a dead loop is also paused when looks for it are rare; a rollback is also offered after a loop that failed to start; one-button cards keep their layout |
| `b8a8f7ed` | The how-to `docs/howtos/loops.md` with 17 pictures, and the test that takes them |
| `930440e8` | Corrections from a review of the how-to |
| `f643c712` | One clippy finding in `run_card.rs` |

Where the changes are:

- `crates/codemason-agent/src/session/`: `loop_store.rs` (stored loops, heartbeats),
  `loop_resume.rs`, `processor.rs`
- `crates/codemason-app-core/src/app/`: `loop_commands.rs`, `session_ops.rs`
- `crates/codemason-gui/src/`: `material/run_card.rs`, `panels/session_map/layout.rs`
- Tests: `test_loop_pause.rs`, `test_loop_goal_check.rs` (agent); `test_loop_commands.rs`,
  `test_rollback_flow.rs` (app-core); `test_material_map_card.rs`, `test_session_map_layout.rs`,
  `test_screenshots_loops.rs` (gui)

---

## 3. How loops work now

These facts were checked in the code. Some older text in the docs says otherwise.

1. **Storage.** A loop and its goal are stored per session, so a loop survives a restart. After a
   restart it is paused; it never goes on by itself. Another process counts a loop as dead when
   its heartbeat stops.
2. **Ending.** With a verify command, exit code 0 ends the loop. Without one, a second model call
   checks the goal ("goal check", `loop.judge`), at most `loop.max_goal_checks` times (10).
3. **Budget.** `cost_limit` counts tokens, input and output, of every step. A step sends all tool
   descriptions again, about 52,000 tokens with the built-in tools.
4. **Permissions.** An ordinary question waits 120 seconds. A `Deny`, or no answer, on an edit
   or a command ends the loop with `error`. `checkpoint_timeout_secs` is only for checkpoint
   questions (destructive actions).
5. **Rollback.** The copy of the files is made right before the first tool in `LOOP_WRITE_TOOLS`.
   `Bash` is not in that list (#414).

The `loop` section works only in the user's own config file, not in that of a project.
User guide: [loops.md](../howtos/loops.md). Reference:
[loopprogramming.md](../howtos/loopprogramming.md).

---

## 4. Open work

### Filed as issues

The user asked to file these and **not** to fix them in the session that found them. A new
session needs the user's go-ahead.

- **#412:** `loop.checkpoints` in the config has no effect; it is always `true`.
- **#413:** `loop.error_retry_allowance` in the config has no effect; it is always 3.
- **#414:** rolling back does not undo what a loop changed only through `Bash`, and still says
  `rollback complete`.

When one is fixed, also correct `docs/howtos/loops.md`, which names all three as not working.

### Found, but not filed

The user was told about these and has not decided. Ask before filing or fixing.

| Problem | Where | How sure |
| --- | --- | --- |
| An unknown agent name in `/loop` runs an empty agent without instructions. The fallback to the selected agent is never reached | `loop_dispatch_agent` in `loop_dialog.rs`; `resolve_agent` never fails | Read in the code |
| Agents from agent files probably run as empty ones too | The same call; `resolve_agent_with_customs` is not used | Read in the code, not tried |
| One `Deny`, or 2 minutes without an answer, ends the whole loop. This can be intended (FR-011) | `classify_message` in `error.rs`, `classify_step_failures` in `processor.rs` | Read in the code |
| After `/loop pause` the status line says `/resume to continue`, but `/resume` goes on without the loop | `HALTED` in `status_text.rs` | Text seen in a picture, effect read in the code |
| The docs say that `agent.<name>.max_steps` wins over `loop.max_steps`; loops ignore it | `with_loop_defaults` in `processor.rs`; `docs/howtos/config.md`, `loopprogramming.md` | Read in the code |

### Not proven

- The examples of the how-to ran with a scripted model only, not with a real one.
- Heartbeats of workflows and scheduled runs may have the same weakness after a sleep that loops
  had. Nobody has looked.

### Do not start

- **LXC and Proxmox** (Tasks 11 to 14 of [k8splan.md](../k8splan.md)): no hardware until about
  2027-03-25.
- **Windows tests in CI:** the user wants them to stay off. Windows is only compile-checked. Do not
  propose to turn them on.
- **RUSTSEC-2026-0724** (`zbus`): excepted in `deny.toml` and `.cargo/audit.toml`; the fix was still
  blocked when last checked.

---

## 5. How the user works

1. Usual order: "What is next", they pick, you build and commit locally, "Push and open PR",
   "Turn on Auto-fix", "Check the pr", "Merge", "Update local main".
2. **Push, open, merge, tag and release only when told to.** Look at the open pull requests before a
   push. Merge with a merge commit, and only the head you checked:
   `gh pr merge N --merge --match-head-commit <head>`.
3. Once Auto-fix is on for a pull request, fixes for failed checks, conflicts and review comments
   may be pushed to its branch without asking. Never rebase or force-push it.
4. Often on a phone: short answers, result first, any question last and complete. Times in UTC+7.
5. Pictures are dark only, with made-up content.

Also:

- The user runs the app from the main checkout. Change it only when they ask to update `main`.
- Other sessions work in other worktrees. `.claude/worktrees/tear-off-tabs` belongs to one of them.
- A release commit is called exactly `Version: <version>`. Pushing a tag `v*` publishes the release
  with the text from `CHANGELOG.md`. After that, copy the warning about scheduled jobs from the
  notes of 1.0.201 by hand.
- New changelog entries go under `## [Unreleased]`. After merging a release, check that yours did
  not end up in the released section.

---

## 6. Commands

Run long ones in the background and keep the output in a file under `target/temp/`.

**Loop and session map tests:**

```bash
cargo nextest run --no-fail-fast -p codemason-agent -p codemason-app-core -p codemason-gui -E 'test(test_loop_) + test(test_rollback) + test(poll_rollback) + test(map_card) + test(session_map)'
```

**Before each push.** The first three can run side by side, then the last two:

```bash
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --target-dir target/doccheck
```

```bash
CARGO_TARGET_DIR=target/deadcode RUSTFLAGS="-D unreachable_pub -D dead_code -D unused_imports" cargo check --workspace --lib --all-features
```

```bash
cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings -A clippy::used_underscore_items -A clippy::redundant_pub_crate -A clippy::wildcard_imports
```

```bash
bash .claude/skills/guards/run.sh --no-clippy
```

```bash
cargo nextest run --no-fail-fast --workspace > target/temp/tests.log 2>&1
```

The full test run took about 19 minutes.

**Take the pictures of the loops how-to again:**

```bash
cargo nextest run -p codemason-gui --features screenshots -E 'test(test_screenshots_loops::)'
```

They are written to `target/temp/screenshots/loops/`. Look at each one, then copy them to
`docs/howtos/images/loops/`. The test runs the setup commands from the guide itself, so a change
there changes the test.

**Build the PDF of the how-to**, in `docs/howtos`. The `-f` option keeps each picture at its step:

```bash
pandoc loops.md -f markdown-implicit_figures -o pdf/loops.md.pdf --pdf-engine=xelatex -V mainfont="Liberation Serif" -V monofont="Liberation Mono" -V monofontoptions=Scale=0.8 -V geometry:a4paper,margin=2.5cm
```

The long `/loop general` command of Example 2 runs off the page this way. The PDF in the
repository was built from a copy in which that code block is inline code.

---

## 7. What the session did before

All merged. The pull requests have the details. A few came from other sessions and were only
checked or merged here (#328 and #354, for example).

| Area | Pull requests |
| --- | --- |
| Loops: goal check, `/goal` removed, restart, pause and resume, map cards, safer rollback | #407, #408, #410 |
| Releases | 1.0.201 (#411) |
| Stored tool results, code index speed and size, symbol links | #367, #368, #372, #373, #397 |
| Shared status texts for tests, `/update` | #380, #384, #385, #390, #391, #395 |
| Plugins: settings, tools, slash commands, name clashes | #314, #318, #320, #322 |
| Activity log and `/undo` expiry | #309, #310, #338 |
| Scheduled jobs, backends, sub-agents | #325, #328, #329, #331, #333 |
| Initiatives how-to, README, demo video script | #336, #350, #354, #379 |
| Smaller fixes, tests and CI | #278, #312, #340, #353, #358, #362, #365, #381, #382 |
