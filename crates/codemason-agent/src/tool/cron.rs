//! Scheduled job tools - LLM-callable equivalents of the `/cron` slash commands.
//!
//! These tools give the model direct access to the scheduled jobs so it can
//! create, list, remove, enable, and disable scheduled agent runs without
//! going through the TUI slash-command surface.
//!
//! # Tools
//!
//! - `cron_add`     - create a new scheduled event
//! - `cron_remove`  - delete an event by id
//! - `cron_list`    - list all events
//! - `cron_enable`  - enable an event
//! - `cron_disable` - disable an event
//!
//! All tools read/write through [`codemason_storage::Storage`] via the
//! [`ToolContext::storage`] handle, by the rules of [`crate::scheduled`] that
//! `/cron` and the Cron dialog follow too. A new event belongs to the folder of
//! the session that adds it. Config jobs are neither listed nor changed.

use anyhow::{Context, Result};
use chrono::Utc;
use codemason_types::tool_args::no_parameters_schema;
use serde_json::{Value, json};
use std::sync::Arc;

use super::param_schema::validate_tool_input;
use super::{Tool, ToolContext, ToolOutput};
use crate::scheduled::{AppJobError, NewAppJob, add_app_job, set_app_job_enabled};
use crate::storage::Storage;

/// What a scheduled run's runs do with the session they share, in words.
///
/// A schedule keeps one session (titled with the event id), so this option is
/// what that session's history means from one run to the next. The same two
/// sentences are the ones `codemason_app_core::scheduled_panel` writes on the Cron
/// dialog's cards and in `/cron list`; this crate is below that one, so the
/// words are spelled here rather than reached for.
///
/// # Arguments
///
/// * `reset_session` - the event's stored option.
///
/// # Returns
///
/// The line the `cron_add` and `cron_list` tables show.
fn session_behaviour(reset_session: bool) -> &'static str {
    if reset_session {
        "restarts its session each run"
    } else {
        "continues its session each run"
    }
}

// -- cron_add -------------------------------------------------------------

/// Create a new scheduled cron event.
pub struct CronAddTool;

#[async_trait::async_trait]
impl Tool for CronAddTool {
    fn name(&self) -> &'static str {
        "cron_add"
    }

    fn description(&self) -> &'static str {
        "Create a new scheduled agent run (cron event). REQUIRED parameters: 'id' \
         (unique event name), 'agent' (agent type to run, e.g. 'general' or 'coder'), \
         'schedule' (schedule expression), and 'prompt' (the prompt the agent executes). \
         Schedule grammar supports three forms: 'at <timestamp>' (one-shot), \
         'from <timestamp> every <duration>' (repeating from a start time), and \
         'every <duration>' (repeating from now). Timestamps accept ISO-8601 \
         ('2025-01-15T09:00:00Z') or natural-language ('5pm', '5:30pm', '17:00', \
         '5am tomorrow'). Durations use <int><unit> where unit is m, h, d, w, or mo. \
         New events are enabled by default. Common gotcha: the 'id' must be unique; \
         inserting a duplicate id fails."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Unique event identifier (cronname). Used as the primary key."
                },
                "agent": {
                    "type": "string",
                    "description": "Agent type to run when the event fires, e.g. 'general', 'coder'."
                },
                "schedule": {
                    "type": "string",
                    "description": "Schedule expression. Forms: 'at <timestamp>', 'from <timestamp> every <duration>', 'every <duration>'."
                },
                "prompt": {
                    "type": "string",
                    "description": "The prompt the agent executes when the event fires."
                },
                "reset_session": {
                    "type": "boolean",
                    "description": "Whether each run restarts the event's session with an empty history (default true). false keeps the session's history, so each run continues the conversation the previous one left: what a job that builds on its own earlier findings wants, at the cost of a session that grows with every run."
                }
            },
            "required": ["id", "agent", "schedule", "prompt"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "cron:write"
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
        // every event had before the option existed.
        let reset_session = input["reset_session"].as_bool().unwrap_or(true);

        let storage = ctx
            .storage
            .as_ref()
            .context("cron_add requires storage (SQLite) but none is available")?;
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
        .context("cron_add storage task join error")?
        .map_err(|e| match e {
            AppJobError::BadSchedule { text, reason } => {
                anyhow::anyhow!("Failed to parse schedule '{text}': {reason}")
            }
            other => other.into(),
        })?;

        let next_due = job.next_due.to_rfc3339();
        // FR-008: no byte-offset slicing; `truncate_bytes` steps back to a char
        // boundary so a multi-byte codepoint in the prompt cannot panic, and
        // leaves the prompt unchanged when it already fits (no stray ellipsis).
        let prompt_preview = codemason_types::strutil::truncate_bytes(&job.prompt, 80);

        let content = format!(
            "[ok] Scheduled event created.\n\n\
             | Field | Value |\n|---|---|\n\
             | ID | `{}` |\n\
             | Agent | `{}` |\n\
             | Schedule | `{}` |\n\
             | Session | {} |\n\
             | Next due | {next_due} |\n\
             | Prompt | \"{prompt_preview}\" |",
            job.id,
            job.agent,
            job.schedule,
            session_behaviour(reset_session),
        );

        let metadata = json!({
            "id": job.id,
            "agent": job.agent,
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

// -- cron_remove ----------------------------------------------------------

/// Delete a scheduled cron event by id.
pub struct CronRemoveTool;

#[async_trait::async_trait]
impl Tool for CronRemoveTool {
    fn name(&self) -> &'static str {
        "cron_remove"
    }

    fn description(&self) -> &'static str {
        "Delete a scheduled cron event by its id. REQUIRED parameter: 'id' (string). \
         Returns success if the event was removed, or a not-found message if no event \
         with that id exists. Common gotcha: deletion is permanent and cannot be undone."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The event id to delete."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "cron:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("cron_remove requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let removed = tokio::task::spawn_blocking(move || storage.delete_app_job(&id))
            .await
            .context("cron_remove storage task join error")??;

        if removed {
            Ok(ToolOutput {
                content: format!(
                    "[ok] Event `{}` removed.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "removed": true })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Event `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "removed": false })),
            })
        }
    }
}

// -- cron_list ------------------------------------------------------------

/// List all scheduled cron events.
pub struct CronListTool;

#[async_trait::async_trait]
impl Tool for CronListTool {
    fn name(&self) -> &'static str {
        "cron_list"
    }

    fn description(&self) -> &'static str {
        "List all scheduled cron events. No required parameters. Returns a table of \
         all events with their id, agent, schedule, enabled status, next-due timestamp, \
         and prompt preview. Use this to discover existing scheduled runs before \
         modifying them."
    }

    fn parameters_schema(&self) -> Value {
        no_parameters_schema()
    }

    fn permission_category(&self) -> &'static str {
        "cron:read"
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let storage = ctx
            .storage
            .as_ref()
            .context("cron_list requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let rows = tokio::task::spawn_blocking(move || storage.list_app_jobs())
            .await
            .context("cron_list storage task join error")??;

        if rows.is_empty() {
            return Ok(ToolOutput {
                content: "[i]  No scheduled events.".to_string(),
                metadata: Some(json!({ "count": 0 })),
            });
        }

        let count = rows.len();
        let mut lines = vec![
            format!("Found {count} scheduled event(s):\n"),
            "| ID | Agent | Schedule | Enabled | Session | Next Due | Prompt |".to_string(),
            "|---|---|---|---|---|---|---|".to_string(),
        ];

        for row in &rows {
            // FR-008: char-boundary-safe truncation, no byte-offset slicing.
            let prompt_preview = codemason_types::strutil::truncate_bytes(&row.prompt, 40);
            let enabled_str = if row.enabled { "[ok]" } else { "[x]" };
            lines.push(format!(
                "| `{}` | `{}` | `{}` | {} | {} | {} | \"{}\" |",
                row.id,
                row.agent,
                row.schedule,
                enabled_str,
                session_behaviour(row.reset_session),
                row.next_due.to_rfc3339(),
                prompt_preview,
            ));
        }

        Ok(ToolOutput {
            content: lines.join("\n"),
            metadata: Some(json!({ "count": count })),
        })
    }
}

// -- cron_enable / cron_disable -------------------------------------------

/// Switches event `id` on or off. Returns `false` when there is none.
async fn switch(storage: Arc<Storage>, id: String, enabled: bool) -> Result<bool> {
    let switched = tokio::task::spawn_blocking(move || {
        set_app_job_enabled(&storage, &id, enabled, Utc::now())
    });
    match switched.await.context("cron storage task join error")? {
        Ok(_) => Ok(true),
        Err(AppJobError::Unknown(_)) => Ok(false),
        Err(refused) => Err(refused.into()),
    }
}

/// Enable a scheduled cron event.
pub struct CronEnableTool;

#[async_trait::async_trait]
impl Tool for CronEnableTool {
    fn name(&self) -> &'static str {
        "cron_enable"
    }

    fn description(&self) -> &'static str {
        "Enable a scheduled cron event so the scheduler will fire it. REQUIRED \
         parameter: 'id' (string). Returns success if the event was enabled, or a \
         not-found message if no event with that id exists."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The event id to enable."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "cron:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("cron_enable requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let updated = switch(storage, id, true).await?;

        if updated {
            Ok(ToolOutput {
                content: format!(
                    "[ok] Event `{}` enabled.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": true })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Event `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": false })),
            })
        }
    }
}

/// Disable a scheduled cron event.
pub struct CronDisableTool;

#[async_trait::async_trait]
impl Tool for CronDisableTool {
    fn name(&self) -> &'static str {
        "cron_disable"
    }

    fn description(&self) -> &'static str {
        "Disable a scheduled cron event so the scheduler skips it. REQUIRED \
         parameter: 'id' (string). Returns success if the event was disabled, or a \
         not-found message if no event with that id exists."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The event id to disable."
                }
            },
            "required": ["id"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "cron:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let id = input["id"]
            .as_str()
            .context("Missing required 'id' parameter")?
            .to_string();

        let storage = ctx
            .storage
            .as_ref()
            .context("cron_disable requires storage (SQLite) but none is available")?;
        let storage = Arc::clone(storage);

        let updated = switch(storage, id, false).await?;

        if updated {
            Ok(ToolOutput {
                content: format!(
                    "[||]  Event `{}` disabled.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": false })),
            })
        } else {
            Ok(ToolOutput {
                content: format!(
                    "[!] Event `{}` not found.",
                    input["id"].as_str().unwrap_or("")
                ),
                metadata: Some(json!({ "id": input["id"], "enabled": true })),
            })
        }
    }
}
