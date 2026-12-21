//! `team_idle` - Teammate reports idle state; fires `TeammateIdle` hook.

use anyhow::Result;
use serde_json::{Value, json};

use super::team_task_complete::cap_task_result;
use super::{Tool, ToolContext, ToolOutput};
use crate::event::Event;
use crate::team::config::MemberStatus;
use crate::team::manager::HookOutcome;
use crate::team::{HookEvent, TaskStore, TeamStore, find_team_dir, run_team_hook};

/// Teammate notifies lead it has no more work (idle state).
pub struct TeamIdleTool;

#[async_trait::async_trait]
impl Tool for TeamIdleTool {
    fn name(&self) -> &'static str {
        "team_idle"
    }

    fn description(&self) -> &'static str {
        "Notify the team lead that you have no more tasks to work on (idle state). \
             This triggers the TeammateIdle hook if configured. REQUIRED parameter: \
             'team_name' (string). Optional: 'summary' (string) describing work completed \
             before going idle; 'gave_up_reason' (string) when your in-progress task could \
             NOT be done: it cancels that task and records why, so tasks that depend on it do \
             not start. Never pass it for finished work - call team_task_complete for that. \
             Common gotcha: use team_task_claim first to verify no tasks \
             remain; the tool blocks idle transitions while InProgress tasks are assigned \
             to you, unless you pass 'gave_up_reason'."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "team_name": {
                    "type": "string",
                    "description": "Name of the team (required)"
                },
                "summary": {
                    "type": "string",
                    "description": "Optional summary of work completed before going idle"
                },
                "gave_up_reason": {
                    "type": "string",
                    "description": "Optional. Why your in-progress task could not be done. Cancels the task and keeps the reason for the lead. Not for finished work. Cut at 16 KiB."
                }
            },
            "required": ["team_name"],
            "additionalProperties": false
        })
    }
    fn permission_category(&self) -> &'static str {
        "team:communicate"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let team_name = input
            .get("team_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter: team_name"))?;

        let summary = input
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("No summary provided.");

        let gave_up_reason = input
            .get("gave_up_reason")
            .and_then(|v| v.as_str())
            .map(str::trim);

        let team_dir = find_team_dir(&ctx.working_dir, team_name)
            .ok_or_else(|| anyhow::anyhow!("Team '{team_name}' not found"))?;
        let agent_id = super::team_caller::resolve_caller(ctx, team_name, &team_dir)?
            .agent_id()
            .to_string();

        // Guard: block idle if this agent still has InProgress tasks that aren't completed.
        // This prevents teammates from going idle mid-task, which leaves tasks stuck.
        // A reason for giving the task up is the way past it. Without a task in
        // progress a reason, even a blank one, has nothing to act on and must not
        // keep the teammate from idling.
        let list = TaskStore::open(&team_dir)?.read_blocking().await?;
        let giving_up = match (list.in_progress_for(&agent_id), gave_up_reason) {
            (None, _) => None,
            (Some(active), Some("")) => anyhow::bail!(
                "gave_up_reason is blank: say why task '{}' could not be done, or call \
                 `team_task_complete` if it is finished",
                active.id
            ),
            (Some(active), Some(reason)) => Some((active.id.clone(), cap_task_result(reason).0)),
            (Some(active), None) => {
                return Ok(ToolOutput {
                    content: format!(
                        "[!] You cannot go idle while task '{}' is still in progress.\n\
                         Title: {}\n\
                         Call `team_task_complete` (task_id: '{}') first, then call \
                         `team_task_claim` to pick up more work or `team_idle` once done.\n\
                         If the task could not be done, call `team_idle` again with \
                         `gave_up_reason` instead.",
                        active.id, active.title, active.id
                    ),
                    metadata: Some(json!({
                        "team_name": team_name,
                        "agent_id": agent_id,
                        "blocked_by_task": active.id,
                        "idle_blocked": true,
                    })),
                });
            }
        };

        // Run TeammateIdle hook before committing idle state.
        let mut hook_input = json!({
            "team_name": team_name,
            "agent_id": agent_id,
            "summary": summary
        });
        // A gate that cannot tell a give-up from finished work could reject it
        // until the teammate just ends its turn, which counts as finished.
        if let Some((_, reason)) = &giving_up {
            hook_input["gave_up_reason"] = json!(reason);
        }
        let outcome = run_team_hook(
            &team_dir,
            HookEvent::TeammateIdle,
            Some(&hook_input.to_string()),
        )
        .await;

        if let HookOutcome::Feedback(feedback) = outcome {
            // Hook rejected idle - keep teammate working. FR-008: the move goes
            // through the manager's single status writer, so it is validated
            // against the transition table and published as one
            // `TeammateStatusChanged` instead of silently rewriting
            // `config.json`.
            super::set_member_status_through_manager(
                ctx, &team_dir, &agent_id, "working", "resumed",
            )
            .await?;
            return Ok(ToolOutput {
                content: format!(
                    "TeammateIdle hook rejected idle for '{agent_id}'. \
                     Feedback: {feedback}\n\
                     Please address the feedback and try again."
                ),
                metadata: Some(json!({
                    "team_name": team_name,
                    "agent_id": agent_id,
                    "hook_rejected": true,
                    "feedback": feedback
                })),
            });
        }

        // Give the task up after the hook, so a teammate it sends back to work
        // still has its task, and before the idle move, because a swarm takes
        // an idle teammate with a task in progress as finished.
        let gave_up_task = match giving_up {
            Some((task_id, reason)) => TaskStore::open(&team_dir)?
                .give_up(&task_id, &agent_id, reason)?
                .map(|task| task.id),
            None => None,
        };
        let give_up_note = match (&gave_up_task, gave_up_reason) {
            (Some(id), _) => format!("Task '{id}' is cancelled and records why you gave it up.\n"),
            (None, Some(_)) => {
                "No task of yours is in progress now, so nothing was cancelled. If work could \
                 not be done, tell the lead with `team_message`.\n"
                    .to_string()
            }
            (None, None) => String::new(),
        };

        // Mark the member as idle (FR-008: through the single status writer,
        // which also clears `current_task_id`).
        super::set_member_status_through_manager(
            ctx,
            &team_dir,
            &agent_id,
            "idle",
            "reported_idle",
        )
        .await?;

        // M3-T4: publish TeammateIdle so `team_wait` and the TUI/SSE observe
        // the idle transition even when the mailbox poll loop does not deliver
        // an `IdleNotify` message. We lack the lead's session id in the tool
        // context, so derive it from the on-disk team config.
        let lead_session_id = TeamStore::load(&team_dir)
            .ok()
            .map(|s| s.config.lead_session_id.clone())
            .unwrap_or_else(|| ctx.session_id.clone());
        ctx.event_bus.publish(Event::TeammateIdle {
            session_id: lead_session_id,
            team_name: team_name.to_string(),
            agent_id: agent_id.clone(),
        });

        // FR-015: the status writer already asked `auto_claim_tasks` what this
        // idle means - either "hold me idle" or "give me the next task", and in
        // the second case it claimed a task and moved the member to `Working`.
        // Reading the roster back is how the reply tells the teammate which
        // happened: telling it to wait for work when it has just been given some
        // would leave it parked on a task it never started.
        let claimed = TeamStore::load(&team_dir)
            .ok()
            .and_then(|store| {
                store
                    .config
                    .member_by_id(&agent_id)
                    .map(|m| (m.status, m.current_task_id.clone()))
            })
            .and_then(|(status, task_id)| {
                // `Working` plus a held task is the auto-claim's footprint.
                (status == MemberStatus::Working)
                    .then_some(task_id)
                    .flatten()
            });

        if let Some(task_id) = claimed {
            return Ok(ToolOutput {
                content: format!(
                    "Teammate '{agent_id}' reported idle in team '{team_name}', and \
                     `auto_claim_tasks` immediately claimed task '{task_id}' for it.\n\
                     {give_up_note}Summary: {summary}\n\
                     Start that task now: read it with `team_task_list`, then work it and \
                     call `team_task_complete` when it is done."
                ),
                metadata: Some(json!({
                    "team_name": team_name,
                    "agent_id": agent_id,
                    "status": "working",
                    "auto_claimed_task_id": task_id,
                    "gave_up_task": gave_up_task,
                    "summary": summary
                })),
            });
        }

        Ok(ToolOutput {
            content: format!(
                "Teammate '{agent_id}' is now idle in team '{team_name}'.\n\
                            {give_up_note}Summary: {summary}\n\
                            Waiting for new tasks or shutdown instructions."
            ),
            metadata: Some(json!({
                "team_name": team_name,
                "agent_id": agent_id,
                "status": "idle",
                "gave_up_task": gave_up_task,
                "summary": summary
            })),
        })
    }
}
