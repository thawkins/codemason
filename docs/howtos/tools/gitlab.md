# Tools — GitLab

Native GitLab tools for issues, merge requests, pipelines, and jobs. Requires
`/gitlab setup` authentication and a GitLab-backed git remote.

| Tool | Description |
|------|-------------|
| `gitlab_list_issues` | List issues. |
| `gitlab_get_issue` | Get issue details. |
| `gitlab_create_issue` | Create an issue. |
| `gitlab_comment_issue` | Comment on an issue. |
| `gitlab_close_issue` | Close an issue. |
| `gitlab_list_mrs` | List merge requests. |
| `gitlab_get_mr` | Get MR details. |
| `gitlab_create_mr` | Create a merge request. |
| `gitlab_merge_mr` | Merge an MR. |
| `gitlab_approve_mr` | Approve an MR. |
| `gitlab_reply_to_discussion` | Reply on an MR discussion. |
| `gitlab_resolve_discussion` | Resolve an MR discussion. |
| `gitlab_list_pipelines` | List pipelines. |
| `gitlab_get_pipeline` | Get pipeline details. |
| `gitlab_list_jobs` | List jobs in a pipeline. |
| `gitlab_get_job` | Get job details. |
| `gitlab_get_job_log` | Get job log output. |
| `gitlab_retry_job` | Retry a failed job. |
| `gitlab_cancel_job` | Cancel a running job. |
| `gitlab_retry_pipeline` | Retry a pipeline. |
| `gitlab_cancel_pipeline` | Cancel a pipeline. |

**Visibility switch:** `gitlab`.

---

## gitlab_list_issues

**Arguments**

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `state` | enum | no | `opened` (default), `closed`, `all` | `"opened"` |
| `labels` | string | no | Comma-separated label names | `"bug"` |
| `limit` | integer | no | Max issues to return (default 20, max 100) | `20` |

---

## gitlab_get_issue / gitlab_close_issue

Get full issue details, or close an issue.

**Arguments**

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Issue internal ID (project-scoped) |
| `comment` | string | no (close) | Closing note posted before closing |

---

## gitlab_create_issue

**Arguments**

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `title` | string | yes | Issue title | `"Pipeline failing on main"` |
| `description` | string | no | Description in markdown | — |
| `labels` | string | no | Comma-separated labels | `"bug"` |
| `assignee_ids` | string | no | Comma-separated user IDs to assign | `"42,57"` |

---

## gitlab_comment_issue

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Issue internal ID |
| `body` | string | yes | Comment text |

---

## gitlab_list_mrs

**Arguments**

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `state` | enum | no | `opened` (default), `merged`, `closed`, `all` | `"opened"` |
| `target_branch` | string | no | Filter by target branch | `"main"` |
| `limit` | integer | no | Max MRs to return (default 20, max 100) | `20` |

---

## gitlab_get_mr

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Merge request internal ID |

---

## gitlab_create_mr

**Arguments**

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `title` | string | yes | MR title | `"Add greet subcommand"` |
| `source_branch` | string | yes | Source branch | `"feature/greet"` |
| `target_branch` | string | yes | Target branch | `"main"` |
| `description` | string | no | Description in markdown | — |
| `draft` | boolean | no | Create as a draft MR | `true` |

---

## gitlab_merge_mr / gitlab_approve_mr

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Merge request internal ID |
| `squash` | boolean | no (merge) | Squash commits on merge (default `false`) |
| `delete_source_branch` | boolean | no (merge) | Delete the source branch after merge (default `false`) |
| `message` | string | no (merge) | Merge commit message |
| `sha` | string | no (merge) | Head commit to pin the merge to; the forge refuses the merge if the branch has moved past it |

Pass `sha` whenever the merge follows a readiness check: without it the forge
merges whatever the source branch head is by the time the call arrives, which
can be a commit nobody looked at.

---

## gitlab_reply_to_discussion

Reply on an existing merge request discussion, so the reviewer reads the answer
where they wrote the comment. GitLab keeps every MR comment in a discussion, so
this is also the pair of `gitlab_resolve_discussion`.

The discussion id is not in the MR details: an Auto-fix wake-up quotes it as
`discussion_id` beside each note it lists.

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Merge request internal ID |
| `discussion_id` | string | yes | Discussion id |
| `body` | string | yes | Reply text (markdown supported) |

---

## gitlab_resolve_discussion

Mark a discussion resolved once its note has been addressed and answered, or
reopen it with `resolved: false`. An unresolved resolvable discussion is what
keeps an MR with nothing else wrong from being reported ready.

GitLab refuses a discussion it reports as not resolvable (a plain MR comment):
that one needs no resolution and the refusal is not a failure. A discussion whose
notes are all non-resolvable is reported as having no state to set, rather than
reported resolved.

`resolved` is checked before a credential is asked for: a value that is not a
boolean (a string `"false"`, say) is refused rather than read as `true`, which
would resolve the very discussion the call asked to reopen.

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `iid` | integer | yes | Merge request internal ID |
| `discussion_id` | string | yes | Discussion id |
| `resolved` | boolean | no | Resolve (default `true`) or reopen |

---

## gitlab_list_pipelines / gitlab_get_pipeline

| Argument | Type | Required | Description | Typical value |
|----------|------|----------|-------------|---------------|
| `status` | enum | no (`list`) | `running`, `pending`, `success`, `failed`, `canceled` | `"failed"` |
| `ref` | string | no (`list`) | Filter by branch or tag name | `"main"` |
| `limit` | integer | no (`list`) | Max pipelines to return (default 20, max 100) | `20` |
| `pipeline_id` | integer | yes (`get`) | Pipeline ID (the global ID from the pipeline URL, not an IID) | — |

---

## gitlab_list_jobs / gitlab_get_job / gitlab_get_job_log

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `pipeline_id` | integer | yes (`list_jobs`) | Pipeline to list jobs for |
| `job_id` | integer | yes (`get_job`, `get_job_log`) | Job ID |
| `scope` | enum | no (`list_jobs`) | `created`, `pending`, `running`, `failed`, `success`, `canceled`, `skipped`, `manual` |
| `tail` | integer | no (`get_job_log`) | Lines from the end of the log to return (default 200, max 2000) |

`gitlab_get_job_log` returns the tail of the job's trace output (see `tail`).

---

## gitlab_retry_job / gitlab_cancel_job / gitlab_retry_pipeline / gitlab_cancel_pipeline

| Argument | Type | Required | Description |
|----------|------|----------|-------------|
| `job_id` | integer | yes (job tools) | Job ID |
| `pipeline_id` | integer | yes (pipeline tools) | Pipeline ID |

**Example:**
```text
gitlab_list_pipelines status="failed"
gitlab_list_jobs pipeline_id=12345
gitlab_get_job_log job_id=67890
gitlab_retry_job job_id=67890
```
