//! `team_shutdown_ack` - Teammate acknowledges a shutdown request.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolOutput};
use crate::team::{Mailbox, MailboxMessage, MemberStatus, MessageType, TeamStore, find_team_dir};

/// Teammate acknowledges shutdown; marks itself as Stopped.
pub struct TeamShutdownAckTool;

#[async_trait::async_trait]
impl Tool for TeamShutdownAckTool {
    fn name(&self) -> &'static str {
        "team_shutdown_ack"
    }

    fn description(&self) -> &'static str {
        "Acknowledge a shutdown request from the team lead. REQUIRED parameter: \
             'team_name' (string). Call this after receiving a shutdown_request via \
             team_read_messages; the teammate session will terminate after this call. \
             Common gotcha: this only marks the teammate as stopped - it does not free \
             the team directory; call team_cleanup after all members have acknowledged."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "team_name": {
                    "type": "string",
                    "description": "Name of the team (required)"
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

        let team_dir = find_team_dir(&ctx.working_dir, team_name)
            .ok_or_else(|| anyhow::anyhow!("Team '{team_name}' not found"))?;
        let agent_id = super::team_caller::resolve_caller(ctx, team_name, &team_dir)?
            .agent_id()
            .to_string();

        // Issue #70: the status update, the ack and the id cleanup run as one
        // blocking job spawned before any await, so a cancel cannot split them.
        {
            let team_dir = team_dir.clone();
            let agent_id = agent_id.clone();
            let session_id = ctx.session_id.clone();
            super::team_write_job::run_blocking(move || {
                acknowledge_shutdown(&team_dir, &agent_id, &session_id)
            })
            .await?;
        }

        Ok(ToolOutput {
            content: format!(
                "Shutdown acknowledged. Teammate '{agent_id}' will now terminate.\n\
                 Goodbye from team '{team_name}'."
            ),
            metadata: Some(json!({
                "team_name": team_name,
                "agent_id": agent_id,
                "status": "stopped"
            })),
        })
    }
}

/// Mark the teammate `Stopped`, send the lead a `ShutdownAck` correlated with
/// the member's `shutdown_request_id`, and clear that id, as one unit.
///
/// # Arguments
/// * `team_dir` - the team directory.
/// * `agent_id` - the acknowledging teammate.
/// * `session_id` - the teammate's authenticated session id.
///
/// # Errors
/// Returns an error if the roster or the lead mailbox cannot be written.
fn acknowledge_shutdown(team_dir: &Path, agent_id: &str, session_id: &str) -> Result<()> {
    // Mark member as Stopped, and read the correlation id under the same
    // lock: M5-T4 copies the member's shutdown_request_id so the lead can
    // pair request/ack.
    let correlation_id = TeamStore::update(team_dir, |config| {
        let Some(member) = config.member_by_id_mut(agent_id) else {
            return Ok(None);
        };
        member.status = MemberStatus::Stopped;
        member.current_task_id = None;
        Ok(member.shutdown_request_id.clone())
    })?;

    // Send ack to lead mailbox.
    let lead_mailbox = Mailbox::open(team_dir, "lead")?;
    let mut msg = MailboxMessage::new(
        agent_id.to_string(),
        "lead".to_string(),
        MessageType::ShutdownAck,
        format!("Teammate '{agent_id}' acknowledges shutdown and is terminating."),
    )
    // SEC-codemason-team-003 (SECTASKS T-018): authenticated sender session id.
    .with_sender_session(session_id);
    msg.correlation_id = correlation_id;
    lead_mailbox.push(msg)?;

    // M5-T4: clear the member's shutdown_request_id now that the ack is sent.
    TeamStore::update(team_dir, |config| {
        if let Some(m) = config.member_by_id_mut(agent_id) {
            m.shutdown_request_id = None;
        }
        Ok(())
    })
}
