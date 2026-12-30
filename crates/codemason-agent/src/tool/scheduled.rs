//! Scheduled job tools - LLM-callable counterparts of `/scheduled`.
//!
//! These tools give the model direct access to the scheduled jobs so it can
//! create, list, remove, enable, and disable scheduled agent runs without
//! going through the TUI slash-command surface.
//!
//! # Tools
//!
//! - `scheduled_add`     - create a new scheduled job
//! - `scheduled_remove`  - delete a job by id
//! - `scheduled_list`    - list all jobs
//! - `scheduled_enable`  - enable a job
//! - `scheduled_disable` - disable a job
//!
//! All tools read/write through [`codemason_storage::Storage`] via the
//! [`ToolContext::storage`] handle, by the rules of [`crate::scheduled`] that
//! `/scheduled` and the Scheduled dialog follow too. A new job belongs to the
//! folder of the session that adds it. Config jobs are neither listed nor
//! changed. A job that runs a workflow can be listed, disabled and removed here,
//! but only a person can make or enable one.

use anyhow::{Context, Result};
use chrono::Utc;
use codemason_types::JobWork;
use codemason_types::tool_args::no_parameters_schema;
use serde_json::{Value, json};
use std::sync::Arc;

use super::param_schema::validate_tool_input;
use super::{Tool, ToolContext, ToolOutput};
use crate::scheduled::{
    AppJobError, NewAppJob, add_app_job, damaged_job_warning, set_app_job_enabled,
};
use crate::storage::Storage;

/// What a job's runs do with the session they share, in words.
///
/// A job keeps one session (titled with the job id), so this option is what
/// that session's history means from one run to the next. The same two
/// sentences are the ones `codemason_app_core::scheduled_panel` writes on the
/// Scheduled dialog's cards and in `/scheduled list`; this crate is below that
/// one, so the words are spelled here rather than reached for.
///
/// # Arguments
///
/// * `reset_session` - the job's stored option.
///
/// # Returns
///
/// The line the `scheduled_add` and `scheduled_list` tables show.
fn session_behaviour(reset_session: bool) -> &'static str {
    if reset_session {
        "restarts its session each run"
    } else {
        "continues its session each run"
    }
}

// -- scheduled_add -------------------------------------------------------------

/// Create a new scheduled job.
pub struct ScheduledAddTool;

#[async_trait::async_trait]
impl Tool for ScheduledAddTool {
    fn name(&self) -> &'static str {
        "scheduled_add"
    }

    fn description(&self) -> &'static str {
        "Create a new scheduled job (a scheduled agent run). REQUIRED parameters: 'id' \
         (unique job name), 'agent' (agent type to run, e.g. 'general' or 'coder'), \
         'schedule' (schedule expression), and 'prompt' (the prompt the agent executes). \
         Schedule grammar supports three forms: 'at <timestamp>' (one-shot), \
         'from <timestamp> every <duration>' (repeating from a start time), and \
         'every <duration>' (repeating from now). Timestamps accept ISO-8601 \
         ('2027-01-15T09:00:00Z') or natural-language ('5pm', '5:30pm', '17:00', \
         '5am tomorrow'). Durations use <int><unit> where unit is m, h, d, w, or mo. \
         New jobs are enabled by default. Common gotcha: the 'id' must be unique; \
         inserting a duplicate id fails."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Unique job identifier. Used as the primary key."
                },
                "agent": {
                    "type": "string",
                    "description": "Agent type to run when the job is due, e.g. 'general', 'coder'."
                },
                "schedule": {
                    "type": "string",
                    "description": "Schedule expression. Forms: 'at <timestamp>', 'from <timestamp> every <duration>', 'every <duration>'."
                },
                "prompt": {
                    "type": "string",
                    "description": "The prompt the agent executes when the job is due."
                },
                "reset_session": {
                    "type": "boolean",
                    "description": "Whether each run restarts the job's session with an empty history (default true). false keeps the session's history, so each run continues the conversation the previous one left: what a job that builds on its own earlier findings wants, at the cost of a session that grows with every run."
                }
            },
            "required": ["id", "agent", "schedule", "prompt"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "scheduled:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        // A field such as `webhook` or `notify` must not be dropped silently.
        validate_tool_input(&self.parameters_schema(), &input)?;
        let text = |name: &str| {
            let value = input[name].as_str().map(ToString::to_string);
            value.with_context(|| format!("Missing required '{name}' parameter"))
        };
        let id = text("id")?;
        let agent = text("agent")?;
        let schedule = text("schedule")?;
        let prompt = text("prompt")?;
        // Omitted means the session restarts each run, which is the behaviour
        // every job had before the option existed.
        let reset_session = input["reset_session"].as_bool().unwrap_or(true);

        let storage = ctx
            .storage
            .as_ref()
            .context("scheduled_add requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);
        let folder = ctx.working_dir.clone();

        let job = tokio::task::spawn_blocking(move || {
            let new = NewAppJob {
                id: &id,
                agent: &agent,
                schedule: &schedule,
                prompt: &prompt,
                folder: &folder,
                reset_session,
            };
            add_app_job(&storage, &new, Utc::now())
        })
        .await
        .context("scheduled_add storage task join error")?
        .map_err(|e| match e {
            AppJobError::BadSchedule { text, reason } => {
                anyhow::anyhow!("Failed to parse schedule '{text}': {reason}")
            }
            other => other.into(),
        })?;

        let next_due = job.next_due.to_rfc3339();
        let (agent, prompt) = shown_work(&job.work, 80);

        let content = format!(
            "[ok] Scheduled job created.\n\n\
             | Field | Value |\n|---|---|\n\
             | ID | `{}` |\n\
             | Agent | `{}` |\n\
             | Schedule | `{}` |\n\
             | Session | {} |\n\
             | Next due | {next_due} |\n\
             | Prompt | {prompt} |",
            job.id,
            agent,
            job.schedule,
            session_behaviour(reset_session),
        );

        let metadata = json!({
            "id": job.id,
            "agent": agent,
            "schedule": job.schedule,
            "reset_session": reset_session,
            "next_due": next_due,
        });

        Ok(ToolOutput {
            content,
            metadata: Some(metadata),
        })
    }
}

/// The agent and prompt cells of `work`, the prompt cut to `len` bytes. A
/// workflow job shows its workflow and has no prompt.
fn shown_work(work: &JobWork, len: usize) -> (String, String) {
    match work {
        JobWork::Agent { agent, prompt } => {
            // FR-008: `truncate_bytes` steps back to a char boundary, so a
            // multi-byte codepoint in the prompt cannot panic.
            let preview = codemason_types::strutil::truncate_bytes(prompt, len);
            (agent.clone(), format!("\"{preview}\""))
        }
        JobWork::Workflow(workflow) => (format!("Workflow: {}", workflow.name), "-".to_string()),
    }
}

// -- scheduled_remove ----------------------------------------------------------

/// Delete a scheduled job by id.
pub struct ScheduledRemoveTool;

#[async_trait::async_trait]
impl Tool for ScheduledRemoveTool {
    fn name(&self) -> &'static str {
        "scheduled_remove"
    }

    fn description(&self) -> &'static str {
        "Delete a scheduled job by its id. REQUIRED parameter: 'id' (string). \
         Returns success if the job was removed, or a not-found message if no job \
         with that id exists. Common gotcha: deletion is permanent and cannot be undone."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The job id to delete."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "scheduled:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("scheduled_remove requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let removed = tokio::task::spawn_blocking(move || storage.delete_app_job(&id))
            .await
            .context("scheduled_remove storage task join error")??;

        if removed {
            Ok(ToolOutput {
                content: format!(
                    "[ok] Scheduled job `{}` removed.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "removed": true })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Scheduled job `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "removed": false })),
            })
        }
    }
}

// -- scheduled_list ------------------------------------------------------------

/// List all scheduled jobs.
pub struct ScheduledListTool;

#[async_trait::async_trait]
impl Tool for ScheduledListTool {
    fn name(&self) -> &'static str {
        "scheduled_list"
    }

    fn description(&self) -> &'static str {
        "List all scheduled jobs. No required parameters. Returns a table of \
         all jobs with their id, agent, schedule, enabled status, next-due timestamp, \
         and prompt preview. Use this to discover existing scheduled jobs before \
         modifying them."
    }

    fn parameters_schema(&self) -> Value {
        no_parameters_schema()
    }

    fn permission_category(&self) -> &'static str {
        "scheduled:read"
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let storage = ctx
            .storage
            .as_ref()
            .context("scheduled_list requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let (rows, damaged) = tokio::task::spawn_blocking(move || storage.list_readable_app_jobs())
            .await
            .context("scheduled_list storage task join error")??;

        if rows.is_empty() && damaged.is_empty() {
            return Ok(ToolOutput {
                content: "[i]  No scheduled jobs.".to_string(),
                metadata: Some(json!({ "count": 0 })),
            });
        }

        let count = rows.len();
        let mut lines = vec![
            format!("Found {count} scheduled job(s):\n"),
            "| ID | Agent | Schedule | Enabled | Session | Next Due | Prompt |".to_string(),
            "|---|---|---|---|---|---|---|".to_string(),
        ];

        for row in &rows {
            let (agent, prompt) = shown_work(&row.work, 40);
            let enabled_str = if row.enabled { "[ok]" } else { "[x]" };
            lines.push(format!(
                "| `{}` | `{}` | `{}` | {} | {} | {} | {} |",
                row.id,
                agent,
                row.schedule,
                enabled_str,
                session_behaviour(row.reset_session),
                row.next_due.to_rfc3339(),
                prompt,
            ));
        }
        for job in &damaged {
            lines.push(format!("\n[warn] {}", damaged_job_warning(job)));
        }

        Ok(ToolOutput {
            content: lines.join("\n"),
            metadata: Some(json!({ "count": count })),
        })
    }
}

// -- scheduled_enable / scheduled_disable -------------------------------------------

/// Switches job `id` on or off. Returns `false` when there is none.
///
/// Refuses to switch on a job that runs a workflow: letting one start is the
/// consent for its agents to change files, which only a person gives.
async fn switch(storage: Arc<Storage>, id: String, enabled: bool) -> Result<bool> {
    let switched = tokio::task::spawn_blocking(move || {
        let id = id.trim();
        if enabled
            && let Some(job) = storage.app_job(id)?
            && matches!(job.work, JobWork::Workflow(_))
        {
            anyhow::bail!(
                "`{id}` runs a workflow, so only a person can enable it: with \
                 `/scheduled enable {id}` or in the Scheduled dialog"
            );
        }
        Ok(set_app_job_enabled(&storage, id, enabled, Utc::now()))
    });
    match switched
        .await
        .context("scheduled job storage task join error")??
    {
        Ok(_) => Ok(true),
        Err(AppJobError::Unknown(_)) => Ok(false),
        Err(refused) => Err(refused.into()),
    }
}

/// Enable a scheduled job.
pub struct ScheduledEnableTool;

#[async_trait::async_trait]
impl Tool for ScheduledEnableTool {
    fn name(&self) -> &'static str {
        "scheduled_enable"
    }

    fn description(&self) -> &'static str {
        "Enable a scheduled job so the scheduler will fire it. REQUIRED \
         parameter: 'id' (string). Returns success if the job was enabled, or a \
         not-found message if no job with that id exists. A job that runs a workflow \
         is refused: only a person can enable it."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The job id to enable."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "scheduled:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("scheduled_enable requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let updated = switch(storage, id, true).await?;

        if updated {
            Ok(ToolOutput {
                content: format!(
                    "[ok] Scheduled job `{}` enabled.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": true })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Scheduled job `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": false })),
            })
        }
    }
}

/// Disable a scheduled job.
pub struct ScheduledDisableTool;

#[async_trait::async_trait]
impl Tool for ScheduledDisableTool {
    fn name(&self) -> &'static str {
        "scheduled_disable"
    }

    fn description(&self) -> &'static str {
        "Disable a scheduled job so the scheduler skips it. REQUIRED \
         parameter: 'id' (string). Returns success if the job was disabled, or a \
         not-found message if no job with that id exists."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The job id to disable."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "scheduled:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("scheduled_disable requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let updated = switch(storage, id, false).await?;

        if updated {
            Ok(ToolOutput {
                content: format!(
                    "[||]  Scheduled job `{}` disabled.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": false })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Scheduled job `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": true })),
            })
        }
    }
}
