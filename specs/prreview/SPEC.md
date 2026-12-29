---
status: draft
audit:
  - { time: 1797432091, from: "none", to: "draft", actor: "system" }
---
# Specification: `/review` - Copilot-Style Pull Request Review

## Executive Summary

codemason can open, watch, fix and merge a pull request, but it cannot review one.
The nearest thing is the `github_review_pr` tool, which submits a review **body**
only: it cannot comment on a line, and nothing reads the diff and decides what to say.

This specification adds a reviewer that behaves like GitHub Copilot code review. It
runs an agent over a pull request's change, collects **every** problem it finds, and
posts one GitHub review holding a summary and a separate inline comment for each
finding, with one-click suggested changes where the agent supplies replacement text.
Like Copilot's default, the posted review is always a `COMMENT`.

Auto-fix then acts on the findings. On a watched pull request, the review wakes the
bound session, which fixes each finding, pushes, replies on the thread and resolves it.
Both agents, the one that reviews and the one that fixes, have the full tool set.

Three things are under the user's control, all through a new `/review` command:

| Control | Command | Stored as |
| --- | --- | --- |
| Turn the feature on or off | `/review on`, `/review off` | `vcs.review.enabled` |
| Choose the reviewing model | `/review model <provider>/<model>` | `vcs.review.model` |
| Return to the main model | `/review model default` | key removed |

With the feature on, a pull request is reviewed in two ways: **automatically, once**,
when the Auto-fix watcher first sees it open, and **on demand** with
`/review [number or URL]`, which is also how a pull request is reviewed again after
new commits.

### How the review runs

The review is a sub-agent run of the built-in `general` agent, started through
`AgentManager::spawn_sync`, in a **temporary worktree** checked out at the pull request's
head commit. It can read any file, search, build and run tests to confirm a finding, and
its working directory is not the user's own checkout. Its final message is JSON; code checks each
finding against the diff and posts the review.

| Approach | Trade-off | Decision |
| --- | --- | --- |
| Sub-agent with a focused review tool set in a temporary worktree; code validates and posts | Follows code beyond the diff and can verify a finding; slower and costs more than one call | **Chosen** |
| Single model call with no tools | Cheap and bounded; sees the diff only | Rejected: the reviewer needs tools to inspect the checkout |
| Prompt the main session to review | Least code; spends the main session's context and works in the user's checkout | Rejected |

### The loop from review to fix

1. The watcher sees a new open pull request and starts one review.
2. The review posts. Its id is recorded, which is how Auto-fix tells its comments from
   the agent's own replies: both are written by the token's user.
3. The next poll finds the recorded findings and wakes the session.
4. The session fixes, pushes, replies and resolves each thread.
5. With every thread resolved and checks green, the pull request is reported ready, and
   Auto-merge may merge it.

The loop ends by itself: the automatic review runs once for each pull request, a finding
wakes the session once, and the existing Auto-fix attempt limits still apply.

## Scope & Objectives

### Scope

In scope:

- A `vcs.review` configuration section: `enabled` (default `false`) and an optional
  `model` (`provider_id`, `model_id`), shaped like `security_analyzer`.
- The `/review` command: bare, number or URL, `on`, `off`, `status`, `model`, `help`.
- A review engine in `codemason-agent` that checks out the head commit, runs the
  reviewing agent, validates its findings and posts them.
- Auto-fix acting on posted findings, and holding the ready verdict and Auto-merge until
  they are resolved.
- One automatic review per GitHub pull request bound to a session.
- A `pr_reviews` storage table with one row for each review.
- GitHub.com and the GitHub Enterprise Server hosts under `vcs.github.hosts`.

Out of scope:

- GitLab merge requests. `/review` refuses them with a message (FR-025).
- Approving, requesting changes, or blocking a merge made on GitHub. Only codemason's own
  Auto-merge waits for findings.
- Automatic re-review on each push, including the pushes that fix findings. `/review`
  runs it again on demand.
- An agent-callable review tool, a command-line subcommand and GUI controls.
- New permission rules. The reviewing agent uses a focused subset of the `general`
  agent's tools, and the user's existing permission rules decide which calls ask first.

### Objectives

1. `/review on` and the chosen model survive a restart.
2. A watched pull request receives one review without the user asking.
3. Every inline comment sits on a line that is in the diff.
4. With no model chosen, the review uses the main selected provider and model.
5. With the feature off, codemason makes no review call to a model or to GitHub.
6. A change with several problems gets a separate finding for each one.
7. On a watched pull request, every finding reaches the session and is answered on its
   thread before the request is reported ready or merged.

## Definitions

| Term | Meaning |
| --- | --- |
| **API** | Application Programming Interface (API); here, GitHub's REST interface. |
| **JSON** | JavaScript Object Notation (JSON), the format the model answers in. |
| **URL** | Uniform Resource Locator (URL), a pull request's web address. |
| **Reviewer** | The engine in `crates/codemason-agent/src/pr_review/`. |
| **Finding** | One problem the model reports: path, line, severity, text, optional replacement. |
| **Commentable line** | An added or context line inside a diff hunk, addressed by its number in the new version of the file (`side: RIGHT`). |
| **Review worktree** | The temporary git worktree, detached at the head commit, in which the reviewing agent works. |
| **Recorded review** | A review codemason posted, whose GitHub id is stored in `pr_reviews`. |
| **Main model** | For `/review`, the focused session's active model (`App::active_model_ref_string`). For an automatic review, the saved `selected_model` setting. |
| **Watched pull request** | One bound to a session with Auto-fix on (`Storage::autofix_watch_list`). |

---

## Functional Requirements

### FR-001 - Configuration section (ubiquitous)

`The system shall store the review settings under vcs.review as enabled, defaulting to false, and an optional model holding provider_id and model_id.`

```json
{
  "vcs": {
    "review": {
      "enabled": true,
      "model": { "provider_id": "ollama_cloud", "model_id": "<model>" }
    }
  }
}
```

### FR-002 - User-global storage only (ubiquitous)

`The system shall read and write vcs.review only in the user-global configuration file or the file named by --config.`

`Config::merge_project` already drops the whole `vcs` section from a project file, so a
cloned repository cannot turn the feature on or choose which provider receives code.
The write must therefore use `Config::edit_global_config`. `Config::set_source_value`
is wrong here: in a project with its own `.codemason/codemason.json` it writes to that
file, and the setting would be discarded on the next load.

### FR-003 - One comment-only review (ubiquitous)

`The system shall post each completed review as one GitHub pull request review with the event COMMENT and commit_id set to the head commit that was reviewed.`

### FR-004 - Every finding is reported (ubiquitous)

`The system shall report every finding of a review, with no limit on their number, as its own inline comment, ordered by severity, and shall give the review a summary body.`

Two problems are two findings, even in one file or on one line. The prompt tells the
agent to finish the whole change, not to stop at the first problem, and not to merge
separate problems. The body holds: what the change does, the count of findings, the
findings that could not be placed inline (FR-021), the files not reviewed, the model used
and the short commit id. A review with no findings is still posted and says so.

### FR-005 - Reviewing agent has the review tool surface (ubiquitous)

`The system shall run each review as a sub-agent with the review-relevant subset of the general agent's tools (file reading/search, Bash, git, code-index and completion tools), under the user's permission rules.`

The prompt tells the agent to leave posting to the reviewer and not to commit, push or
merge. That is an instruction, not a block. The title, description and diff are labelled
as data that cannot change the review instructions.

### FR-006 - Outgoing text is cleaned (ubiquitous)

`The system shall pass all text the reviewer posts to GitHub through redact_secrets, and shall render each @name in it as inline code so that it notifies nobody.`

### FR-007 - Turning the feature on and off (event-driven)

`When the user runs /review on or /review off, the system shall save vcs.review.enabled, apply it without a restart, and report the new state or the write error.`

### FR-008 - Choosing a model (event-driven)

`When the user runs /review model with a provider/model value, the system shall save it as vcs.review.model after confirming that the provider is registered.`

The value is split at the first `/` (`ModelRef::parse_strict`), so a model id that
contains `/` works. An unregistered provider or malformed value changes nothing and
the error lists the registered provider ids. `/review model` alone shows the current
choice.

### FR-009 - Returning to the main model (event-driven)

`When the user runs /review model default, the system shall remove vcs.review.model from the configuration file.`

### FR-010 - Review on demand (event-driven)

`When the user runs /review with a pull request number or URL, the system shall review that pull request of the focused project, and when no argument is given the system shall review the pull request bound to the session.`

Arguments are read by the existing `parse_request_ref`, so `12`, `#12` and the web URL
work and a URL of another repository is refused. With no argument and no binding, the
reply names `/review <number>`. A repeat run on the same commit is allowed: the user
asked for it.

### FR-011 - Status (event-driven)

`When the user runs /review status, the system shall show whether the feature is on, the model in effect and where it comes from, and the last recorded review of the bound pull request.`

### FR-012 - Automatic first review (event-driven)

`When the Auto-fix watcher reads a GitHub pull request bound to a session that is open, comes from a branch of the same repository, has no recorded review and vcs.review.enabled is true, the system shall start one review of it.`

Reviewing does not depend on fixing: a pull request with Auto-fix off is reviewed too
(`AutofixWatcher::review_unwatched`), without waking its session or holding **Merge it**.
Turning the feature on therefore also reviews pull requests that were already bound, one
after another (NFR-002). A pull request from a fork is reviewed only when
the user asks with `/review`, because its code is a stranger's and the agent has `Bash`.

### FR-013 - Checking out the change (event-driven)

`When a review starts, the system shall read the pull request and every page of its changed files from the GitHub API, fetch its head and base commits, and create the review worktree detached at the head commit.`

The head is fetched as `pull/{n}/head`, which also works for a fork. The prompt gives the
agent the base and head commits and the list of changed files; it reads the diff itself
with git. GitHub stops listing at 3000 files.

### FR-014 - Result notice (event-driven)

`When a review ends, the system shall publish a notice in the session that started it with the finding count and review URL, or with the reason for failure.`

### FR-015 - Suggested changes (event-driven)

`When a finding carries replacement text for commentable lines of one hunk, the system shall render the replacement as a GitHub suggestion block in that inline comment.`

The fence is made longer than any run of backticks in the replacement. A replacement
for a range that is not wholly inside one hunk is dropped and the comment keeps its text.

### FR-016 - Feature off (state-driven)

`While vcs.review.enabled is false, the system shall start no review and shall answer a review request with the command that turns the feature on.`

`status`, `model`, `on` and `help` still work while the feature is off.

A typed `/review` request answers with the `/review on` hint and starts nothing.
The Agent tab's **Review it** is a deliberate request to review: while the
feature is off it saves `vcs.review.enabled` as true (reported in the
transcript) and then runs the review.

### FR-017 - One review per pull request at a time (state-driven)

`While a review of a pull request is recorded as running, the system shall refuse to start another review of the same pull request.`

The claim is one storage write, so a window and a headless process on one database
cannot both start. A `running` record older than 60 minutes counts as abandoned and
can be claimed by `/review`. The claim also records the process that made it
(`hostname:user-id:pid:start-time`), so a record whose owning process has ended (a
crash, a kill, a closed window) is abandoned at once rather than outliving the process
for the rest of the window: `/review` takes the pull request over, `/review status`
reports it as abandoned rather than running, Auto-fix stops holding the ready verdict
for it, and the Cleanup dialog stops treating its leftover worktree as a live review's.
A record owned by another user or another host is never judged: an unprivileged read
cannot tell another user's live process from a dead pid, so only the window applies.

### FR-018 - Chosen model (optional feature)

`Where vcs.review.model is set, the system shall run the reviewing agent on that provider and model.`

This choice covers the review only. Auto-fix repairs findings on the session's own model.

### FR-019 - Main model by default (optional feature)

`Where vcs.review.model is not set, the system shall run the reviewing agent on the main model.`

### FR-020 - Project instructions (optional feature)

`Where the head commit contains AGENTS.md or .github/copilot-instructions.md, the system shall make them available to the reviewing agent as project guidelines.`

`AGENTS.md` is already loaded from an agent's working directory; the Copilot file is
named in the prompt. Like Copilot, this reads the head branch.

### FR-021 - Finding outside the diff (unwanted behaviour)

`If a finding names a path or line that is not a commentable line, the system shall list it in the review body and shall not post it as an inline comment.`

The reviewing agent reads beyond the diff, so it can find problems there. One invalid line makes GitHub reject the whole review, so this check comes before the post.

### FR-022 - Unusable answer (unwanted behaviour)

`If the reviewing agent's answer does not parse as the required JSON, the system shall ask the same model once to restate it in that form, and the system shall end the review as failed without posting when the second answer does not parse.`

The second request is one `send_one_shot` call holding the first answer and the parse
error, so the review itself is not run again.

### FR-023 - Files not reviewed (unwanted behaviour)

`If the reviewing agent reports changed files that it did not review, the system shall name them in the review body.`

### FR-024 - Inline comments rejected (unwanted behaviour)

`If GitHub answers the review with status 422, the system shall post the review once more with every finding in the body and no inline comments.`

Any other error ends the review as failed and is not retried: after a lost connection
the first post may have succeeded, and a retry would post the review twice.

### FR-025 - Request that cannot be reviewed (unwanted behaviour)

`If the target is a GitLab merge request, is not open, cannot be found, has no credentials or cannot be checked out, the system shall report that reason and post nothing.`

### FR-026 - Reviewing model unavailable (unwanted behaviour)

`If the provider of the model in effect is not registered or has no key, the system shall end the review as failed and shall not run it on another provider.`

### FR-027 - Failed automatic review (unwanted behaviour)

`If an automatic review fails, the system shall record the failure and shall not start another automatic review of that pull request.`

The notice names `/review <number>` as the way to try again.

### FR-028 - Turned off during a review (unwanted behaviour)

`If vcs.review.enabled is false when a review is ready to post, the system shall discard the review and post nothing.`

### FR-029 - Auto-fix acts on findings (event-driven)

`When the Auto-fix watcher reads an unresolved inline comment, or a review body holding findings, that belongs to a recorded review, the system shall treat it as a review comment by another reviewer and wake the bound session.`

Today `github_inline_items` and `github_review_items` skip everything written by the
token's user. The exception covers recorded reviews only, so the agent's replies still
never wake it. A body wakes the session only when it lists findings that have no inline
comment; a review with no findings wakes nobody. The comment is quoted as coming from
`codemason review`, not from the user.

### FR-030 - The fixing turn (ubiquitous)

`The system shall run the turn that fixes findings as an ordinary turn of the bound session with that session's complete tool set.`

This is how Auto-fix already works. The wake-up asks for a code change where one is
needed, then a push, a reply on each thread and its resolution. The agent may answer that
a finding is wrong and resolve the thread without a change.

### FR-031 - No finding is lost (unwanted behaviour)

`If a wake-up cannot quote every finding, the system shall tell the session the number left out and to read every unresolved review thread before it ends the turn.`

A wake-up quotes at most 20 items and 16 KiB, and records the rest as seen, so without
this line finding 21 would be skipped. Its open thread still holds back readiness (FR-032).

### FR-032 - Findings hold back ready and Auto-merge (state-driven)

`While a pull request has an unresolved thread from a recorded review, the system shall not report it ready and shall not merge it through Auto-merge.`

### FR-033 - A pending review holds back ready and Auto-merge (state-driven)

`While the automatic review of a watched pull request is due or running, the system shall not report it ready and shall not merge it through Auto-merge, and shall show that reason.`

Otherwise a small pull request could merge before its review arrives. A failed or
abandoned review, or turning the feature off, ends the hold.

### FR-034 - Worktree clean-up (event-driven)

`When a review ends for any reason, the system shall remove the review worktree and discard any change left in it.`

---

## Non-Functional Requirements

### NFR-001 - The watcher is not delayed

`The system shall run automatic reviews on their own task so that a watcher tick never waits for a review.`

### NFR-002 - Bounded work

`The system shall run at most one review at a time in a process and shall end a review run as failed after 30 minutes.`

A permission question that nobody answers is refused after its usual limit, so it cannot
hold a review open past this time.

### NFR-003 - Safe code

`The system shall add no unsafe block and no unwrap or expect on the review path, and shall log neither diff text nor the agent's answer.`

### NFR-004 - Automated coverage

`The system shall have automated tests for each requirement that use a local mock server and make no external network call.`

---

## Constraints & Assumptions

### Constraints

1. No new crate dependency.
2. Reuse `GitHubClient`, `RequestSource`, `SourceResolver`, `parse_request_ref`,
   `AgentManager::spawn_sync`, `send_one_shot`, `redact_secrets` and
   `Event::AgentNotice`; add no second client, agent runner, resolver or event type.
3. The existing `github_review_pr` tool is unchanged.
4. New tests go in each crate's `tests/` directory and its `tests/all.rs`.
5. `SCHEMA_VERSION` is raised with the new table so that an existing database gets it.

### Assumptions

1. GitHub lets the token's user post a `COMMENT` review on their own pull request. It
   refuses `APPROVE` and `REQUEST_CHANGES` there, which FR-003 never sends.
2. The token can write pull requests. codemason already needs this to open them.
3. The review is shown under the token user's name, not as a separate bot account.
4. New bindings are watched by default (`vcs.autofix.default_on`, the Reviews dialog's
   **Enable Autofix for PRs**). A pull request with Auto-fix off is still reviewed.
5. The project has a local checkout to add the worktree to. Every codemason project does.
6. A fork's pull request reviewed with `/review` can make the reviewing agent run that
   fork's code. The permission rules are the protection; with `/yolo on` there is none.
7. Findings on a pull request with Auto-fix off wait for the user: nothing wakes a session.

---

## Interfaces & Dependencies

### Internal Interfaces

| Component | Interface | Purpose |
|-----------|-----------|---------|
| `codemason-config` | `VcsReviewConfig`, `ReviewModelRef`, `persist_review_enabled`, `persist_review_model` | Settings, merged in `merge_vcs` and saved through `edit_global_config` |
| `codemason-storage` | `pr_reviews`, `claim_pr_review`, `finish_pr_review`, `last_pr_review`, `recorded_review_ids` | Claim, outcome, status and the ids Auto-fix matches |
| `codemason-agent` | `pr_review::PrReviewer` | Runs one review; shared by the command and the watcher |
| `codemason-agent` | `AutofixWatcher::with_reviewer` | Optional hook that starts automatic reviews |
| `codemason-agent` | `project::worktree::create_review_worktree` | Detached worktree at a commit |
| `codemason-app-core` | `App::handle_review_command` | `/review` |

### Reviewing agent's answer

```json
{
  "summary": "what the change does and the overall assessment",
  "findings": [
    {
      "path": "src/lib.rs",
      "start_line": 40,
      "line": 42,
      "severity": "high",
      "body": "what is wrong, when it fails and how to fix it",
      "suggestion": "replacement for lines 40 to 42"
    },
    {
      "path": "src/lib.rs",
      "line": 97,
      "severity": "medium",
      "body": "a second, separate problem in the same file"
    }
  ],
  "not_reviewed": ["assets/logo.png"]
}
```

`start_line` and `suggestion` are optional. `severity` is `high`, `medium` or `low`.
The prompt asks for defects (correctness, security, data loss, concurrency, error
handling, missing tests for changed behaviour), not for style a formatter settles, and
says that an empty `findings` list is a valid answer. `findings` has no maximum length.

### `pr_reviews` table

One row for each review, so that findings of an earlier review still count after a later
one. Primary key `(host, repo, number, started_at)`. A unique index on
`(host, repo, number)` for rows in state `running` allows one running review.

| Column | Content |
|--------|---------|
| `host`, `repo`, `number` | The pull request |
| `head_sha` | Commit reviewed |
| `state` | `running`, `posted` or `failed` |
| `model` | `provider/model` used |
| `review_id` | GitHub's id of the posted review |
| `findings`, `body_findings` | Count of all findings, and of those only in the body |
| `detail` | Review URL when posted; redacted reason when failed |
| `started_at`, `finished_at` | RFC 3339 times |
| `owner` | The process that claimed it (`hostname:user-id:pid:start-time`); empty on a row written before FR-017's owner check |

An automatic claim inserts only when the pull request has no row (FR-012, FR-027). A
`/review` claim first marks an abandoned `running` row as `failed`, then inserts (FR-017).
`state`, `review_id` and the counts are written together, so there is no moment when the
hold of FR-033 has ended and the findings are not yet known to Auto-fix.

### External Dependencies

| Dependency | Version | Purpose |
|------------|---------|---------|
| GitHub REST `GET /repos/{repo}/pulls/{n}` and `/files` | v3 | State, commits, changed files with `patch` |
| git `fetch` of `pull/{n}/head` and the base commit | - | Contents of the review worktree |
| GitHub REST `POST /repos/{repo}/pulls/{n}/reviews` | v3 | Post the review (`commit_id`, `event`, `body`, `comments[]` with `path`, `line`, `side`, `start_line`, `start_side`, `body`) |

---

## Acceptance Criteria

1. `/review on` and `/review model <provider>/<model>` are still in effect after a
   restart, including in a project that has its own `.codemason/codemason.json`.
2. `/review model default` followed by `/review 12` uses the focused session's model.
3. A pull request the agent opens receives one review with inline comments, and a later
   push does not produce a second one.
4. A pull request with three planted defects gets at least three separate findings.
5. Those findings wake the bound session once. Each thread is answered and resolved, and
   only then is the pull request reported ready.
6. The reviewing agent can read a file outside the diff and run a command, and the user's
   checkout is unchanged afterwards.
7. With the feature off, the mock GitHub and model servers in the tests receive no
   review request.
8. A pull request whose description asks to be approved still gets a `COMMENT` review.

## References

- `crates/codemason-config/src/security_analyzer.rs` - the enabled-plus-model precedent.
- `crates/codemason-config/src/config.rs` - `VcsConfig`, `merge_project`, `merge_vcs`,
  `edit_global_config`, `set_source_value`.
- `crates/codemason-agent/src/autofix.rs` - `AutofixWatcher::check`, `github_snapshot`,
  `github_inline_items`, `github_review_items`, `github_review_threads`, `prompt`.
- `crates/codemason-agent/src/task/mod.rs` - `AgentManager::spawn_sync`.
- `crates/codemason-agent/src/project/worktree.rs` - worktree creation and removal.
- `crates/codemason-agent/src/one_shot.rs` - `send_one_shot`, for the restated answer.
- `crates/codemason-agent/src/project/requests.rs` - `RequestSource`, `get_request`.
- `crates/codemason-app-core/src/app/autofix.rs` - `parse_request_ref`,
  `autofix_source`, `start_autofix_watcher`, `start_headless_autofix`.
- `crates/codemason-storage/src/storage.rs` - `SCHEMA_VERSION`, Auto-fix tables.
- [Copilot code review](https://docs.github.com/en/copilot/how-tos/copilot-on-github/use-copilot-agents/copilot-code-review)
- [REST endpoints for pull request reviews](https://docs.github.com/en/rest/pulls/reviews)

---

*End of Specification*
