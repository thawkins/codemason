# /review

> PR review: /review [<number or URL>] | on | off | model [<provider>/<model>|default] | status | help

## Overview

`/review` reviews a GitHub pull request the way GitHub Copilot code review
does. A reviewing agent reads the change in a temporary worktree and one review
is posted: a summary body and one inline comment for each problem it finds,
with a one-click suggested change where it supplied replacement text.

It is also the switch and the settings for the feature:

- `/review on` and `/review off` save `vcs.review.enabled` (off by default).
- `/review model <provider>/<model>` picks the reviewing model and
  `/review model default` returns to the main model.
- `/review status` reports the switch, the model in effect and the last
  recorded review of the pull request the session is bound to.
- `/review [<number or URL>]` reviews one now - the pull request given, or the
  one the session is bound to when no argument is given.

The settings are saved in the user-global configuration file (or the file named
by `--config`), never in a project's `.codemason/codemason.json`: a cloned
repository cannot turn reviews on or choose the provider that receives its
code.

With the feature on, the Auto-fix watcher also reviews each GitHub pull request
bound to a session once, by itself, the first time it sees it. See *Automatic reviews*
below.

In the desktop GUI, the **Agent > Run** group's **Review it** asks for
confirmation and then runs `/review` on the pull request the session is bound
to. Because a press of the entry is a deliberate request to review, with
`vcs.review.enabled` false it saves the switch as on first and then runs the
review; a typed `/review` request while reviews are off still answers with the
`/review on` hint and starts nothing. The **Agent > Setup > Reviews** dialog
sets the same `vcs.review` settings: the reviewing provider/model
(**Choose model...** opens the provider and model pickers without touching the
session's own model; **Use main model** clears the choice) and the
**Auto-Review** switch. Its **Enable Autofix for PRs** checkbox
(`vcs.autofix.default_on`) only decides whether new pull requests start with
Auto-fix on; it does not affect reviews.

## Syntax

```
/review                    Review the pull request this session is bound to
/review <number>           Review that pull request (#12 works too)
/review <URL>              Review the pull request at that URL of this project's repository
/review on                 Turn reviews on
/review off                Turn reviews off
/review model              Show the model reviews run on
/review model <provider>/<model>   Run reviews on that model
/review model default      Use the main model again
/review status             On/off, the model in effect and the last recorded review
/review help               Print the usage table
```

`/review on`, `/review off` and `/review status` take no argument: any trailing
word is refused (`/review on now` is an error, not a silent bare `on`).
`/review model` with no value reports the model in effect.

## Subcommands

| Form | Description |
| ---- | ----------- |
| `/review on` | Save `vcs.review.enabled = true` and report the new state and the model reviews will run on. The change applies without a restart. |
| `/review off` | Save `vcs.review.enabled = false`. It also releases the ready-verdict hold a pending automatic review placed on Auto-fix, and a review that has not been posted yet is discarded without posting. |
| `/review model` | Show the model reviews run on and where the choice comes from (`vcs.review.model` or the main model). |
| `/review model <provider>/<model>` | Save `vcs.review.model`. The provider must be registered; the value is split at the first `/`, so a model id that contains `/` works. An unregistered provider or a malformed value changes nothing and the error lists the registered provider ids. |
| `/review model default` | Remove `vcs.review.model` and run reviews on the main model again. |
| `/review status` | Print whether reviews are on, the model in effect and its source, and the last recorded review of the session's bound pull request (posted, running or failed, with its finding counts, model, commit and URL). |
| `/review help` | Print the subcommand table. |

A review request while `vcs.review.enabled` is false starts nothing and answers
`Pull request reviews are **off**. Turn them on with `/review on`.`

## Which model reviews run on

The model is `vcs.review.model` when it is set. Otherwise the main model - the
focused session's active model for a `/review` run, and the model saved as
`selected_model` for an automatic review. The choice covers the review only:
the session that fixes the findings keeps its own model.

## What a review does

1. The reviewer reads the pull request and every page of its changed files, and
   claims the review in the `pr_reviews` table (schema version 24; version 26
   lowercases its host and repo key). While a review of the same pull
   request is recorded as running, another one is refused; a run older than 60
   minutes counts as abandoned and can be claimed again.
2. It fetches the pull request's head (`pull/<n>/head`, which works for a fork
   too) and base commits into the project's repository and checks the head out
   detached in a temporary worktree under the worktree root's own
   `reviews/<project>-<id>/pr-<n>-<short commit>` directory, so it never shares
   a directory with a session worktree. The project's own checkout and branch
   are left alone, and the worktree is removed however the review ends. A
   leftover one (a crashed or killed review) is listed by the Cleanup dialog as
   an orphan; the one a live review still holds is protected there.
3. The built-in `general` agent runs in that worktree with the review-focused
   tool surface (file read/search, Bash, git and code-index tools), under your
   permission rules. Its final message is JSON;
   an answer that does not parse is restated once by the same model and then the
   review fails without posting.
4. Every finding is one inline comment, ordered by severity, on a line that is
   in the diff (an added or context line). A replacement supplied for lines
   inside one hunk becomes a GitHub suggestion block in that comment. A finding
   that names a line outside the diff, and any changed file the agent says it
   did not review, is listed in the review body instead.
5. The review is posted once as a `COMMENT` review pinned to the head commit
   that was reviewed. If GitHub rejects the inline comments with a 422, the
   review is posted once more with every finding in the body and no inline
   comments. The posted summary, findings and suggestions are passed through
   secret redaction and each `@name` outside code is wrapped in inline code, so
   a review notifies nobody.

The outcome is announced in the session that started the review, as a notice:

```
PR #12 (acme/app): review posted - 3 findings - https://github.com/acme/app/pull/12#pullrequestreview-123
PR #12 (acme/app): review failed - <reason>. Run `/review 12` to try again.
PR #12 (acme/app): review not started - <reason>
```

The command itself replies at once (`Reviewing PR #12 of acme/app - the result
will appear in this session.`): the forge and the model are never read on the
UI thread.

## Automatic reviews

With `vcs.review.enabled` true, the Auto-fix watcher starts one review of a
GitHub pull request bound to a session, with Auto-fix on or off, that is open, comes from a branch of the same
repository and has no recorded review. It runs at most one review at a time, so
turning the feature on reviews the already-bound pull requests one after
another.

- A pull request from a fork is reviewed only when you ask with `/review`,
  because the reviewing agent has `Bash`.
- A failed automatic review is recorded and not retried on its own. The notice
  names `/review <number>` as the way to try again.
- New commits do not trigger a review; run `/review` again after a push.
- GitLab merge requests are refused: `/review` reviews GitHub pull requests
  only.

## Auto-fix and findings

When the review has posted, the Auto-fix watcher treats its inline comments and
a body that lists findings as review comments from another reviewer, though the
token's user wrote them, and wakes the bound session. They are quoted as coming
from `codemason review`. The wake-up asks the agent to fix what is wrong, push,
reply on each thread and resolve it; a finding may also be answered as wrong and
its thread resolved without a change. A wake-up quotes at most 20 items and
16 KiB; when more are left out it says how many and to read every unresolved
review thread before ending the turn.

Two things hold back the `ready to merge` notice and Auto-merge:

- an unresolved review thread from a recorded review (reported in the watcher's
  problems as `cannot report ready - ...`);
- an automatic review that is due (`cannot report ready - an automatic review
  is due`) or still running (`cannot report ready - a review is running`).

`/review off` releases the second hold at once.

## Examples

Turn reviews on and check the state:

```
/review on
/review status
```

Review the pull request the session is bound to:

```
/review
```

Review PR #12 of the focused project, then review it again after a push:

```
/review 12
```

Review on your own model, then return to the main model:

```
/review model anthropic/claude-sonnet-4-5
/review model default
```

Show the model in effect:

```
/review model
```

## Output

- `on` / `off` reply `PR review is **on**. Reviews run on <provider>/<model>
  (<source>).` (or `off`).
- `model` replies `Reviews run on <provider>/<model> (<source>).`; setting a
  model replies `Reviews will run on <provider>/<model> (saved in
  vcs.review.model).`; `model default` replies `vcs.review.model removed; reviews
  now use the main model: ...`.
- `status` prints three lines: `**PR review:** on|off`, `**Model in effect:** ...`
  and `**Last review:** ...` (the last recorded review of the bound pull request,
  or why there is none to name: no session open, no binding, none recorded).
- A review request replies `Reviewing PR #<n> of <repo> - the result will appear
  in this session.` and the outcome arrives later as a notice.

## Notes

- Settings writes go through the user-global configuration file only; a project
  config cannot set `vcs.review`.
- Reviews are GitHub pull requests only. A GitLab merge request, a project with
  no remote, a binding of another repository and missing credentials are refused
  with the reason and nothing is posted.
- There is no approving or requesting changes on GitHub: the posted review is
  always a `COMMENT`, and only codemason's own Auto-merge waits for the findings.
- There is no agent-callable review tool, no command-line subcommand and no GUI
  control; the `github_review_pr` tool still submits a review body of your own.

## Related

- `/autofix` - binds a pull request to a session, watches it and acts on review
  comments; a review's findings are handled by the same wake-up
- `/github` - GitHub authentication (`/review` needs a GitHub token for the
  project's host)
- `/model` - the main model, used for reviews when `vcs.review.model` is unset
- [../llmsecurity.md](../llmsecurity.md) - the LLM security analyzer, whose
  `/security` command is the model choice this one is shaped after
