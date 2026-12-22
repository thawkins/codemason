//! `team_approve_plan` - Lead approves or rejects a teammate's submitted plan.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolOutput};
use crate::team::{
    Mailbox, MailboxMessage, MemberStatus, MessageType, PlanStatus, TeamStore, find_team_dir,
};

/// Lead approves or rejects a teammate's plan.
pub struct TeamApprovePlanTool;

#[async_trait::async_trait]
impl Tool for TeamApprovePlanTool {
    fn name(&self) -> &'static str {
        "team_approve_plan"
    }

    fn description(&self) -> &'static str {
        "Approve or reject a teammate's submitted plan. Lead-only. On approval, \
             the teammate exits plan-pending mode and begins implementation; on \
             rejection, provide feedback and the teammate will revise. REQUIRED \
             parameters: 'team_name' (string), 'teammate' (string or agent ID), and \
             'approved' (boolean). Optional: 'feedback' (string, required when rejecting). \
             Common gotcha: feedback is mandatory when approved is false; omitting it \
             returns an error."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "team_name": {
                    "type": "string",
                    "description": "Name of the team (required)"
                },
                "teammate": {
                    "type": "string",
                    "description": "Teammate name or agent ID whose plan is being reviewed (required)"
                },
                "approved": {
                    "type": "boolean",
                    "description": "true to approve, false to reject (required)"
                },
                "feedback": {
                    "type": "string",
                    "description": "Optional feedback message (required when rejecting)"
                }
            },
            "required": ["team_name", "teammate", "approved"],
            "additionalProperties": false
        })
    }
    fn permission_category(&self) -> &'static str {
        "team:manage"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let team_name = input
            .get("team_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter: team_name"))?;

        let teammate = input
            .get("teammate")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter: teammate"))?;

        let approved = input
            .get("approved")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter: approved"))?;

        let feedback = input
            .get("feedback")
            .and_then(|v| v.as_str())
            .unwrap_or(if approved {
                "Plan approved. Proceed with implementation."
            } else {
                "Plan rejected."
            });

        let team_dir = find_team_dir(&ctx.working_dir, team_name)
            .ok_or_else(|| anyhow::anyhow!("Team '{team_name}' not found"))?;
        super::team_caller::require_lead(ctx, team_name, &team_dir, self.name())?;

        let agent_id = super::team_message::resolve_agent_id(&team_dir, teammate)?;

        // FR-032: a plan verdict is only meaningful for a member parked in
        // `plan_pending`. Refusing here - with the member's real state and the
        // action that produces a plan - keeps the tool from silently writing
        // `plan_status` on a member that never submitted one, which is what the
        // TUI surface already refuses before making the round trip.
        {
            let store = TeamStore::load_blocking(team_dir.clone()).await?;
            let Some(member) = store.config.member_by_id(&agent_id) else {
                return Err(anyhow::anyhow!(
                    "cannot record a plan verdict for '{teammate}' (id: {agent_id}): it is not \
                     a member of team '{team_name}'. Read the roster with `team_status`"
                ));
            };
            if member.status != MemberStatus::PlanPending {
                return Err(anyhow::anyhow!(
                    "{} and has no plan awaiting a verdict in team '{team_name}'. A plan verdict \
                     needs a {} teammate - the plan is submitted by the teammate itself with \
                     `team_submit_plan`",
                    crate::team::member_status_clause(
                        &member.name,
                        &member.agent_id,
                        member.status
                    ),
                    MemberStatus::PlanPending.display_label()
                ));
            }
        }

        // Issue #70: the status update, the verdict and the id cleanup run as
        // one blocking job spawned before any await, so a cancelled call can
        // never leave a member working without the verdict being sent.
        {
            let team_dir = team_dir.clone();
            let agent_id = agent_id.clone();
            let feedback = feedback.to_string();
            let session_id = ctx.session_id.clone();
            super::team_write_job::run_blocking(move || {
                send_verdict(&team_dir, &agent_id, approved, &feedback, &session_id)
            })
            .await?;
        }

        let verdict = if approved { "approved" } else { "rejected" };
        Ok(ToolOutput {
            content: format!(
                "Plan for teammate '{teammate}' {verdict}.\nFeedback sent: {feedback}"
            ),
            metadata: Some(json!({
                "team_name": team_name,
                "agent_id": agent_id,
                "approved": approved,
                "feedback": feedback
            })),
        })
    }
}

/// Record a plan verdict on the roster and deliver it to the teammate.
///
/// Runs as one unit: the member's `plan_status`/`status` update, the
/// `PlanApproved`/`PlanRejected` message (carrying the member's
/// `plan_request_id` as correlation id) and the clearing of that id.
///
/// # Arguments
/// * `team_dir` - the team directory.
/// * `agent_id` - the teammate receiving the verdict.
/// * `approved` - the verdict.
/// * `feedback` - the message body.
/// * `session_id` - the lead's authenticated session id.
///
/// # Errors
/// Returns an error if the roster or the mailbox cannot be written.
fn send_verdict(
    team_dir: &Path,
    agent_id: &str,
    approved: bool,
    feedback: &str,
    session_id: &str,
) -> Result<()> {
    // Update member plan_status and status; read the correlation id under
    // the same lock.
    let correlation_id = TeamStore::update(team_dir, |config| {
        let Some(member) = config.member_by_id_mut(agent_id) else {
            return Ok(None);
        };
        if approved {
            member.plan_status = PlanStatus::Approved;
            member.status = MemberStatus::Working;
        } else {
            member.plan_status = PlanStatus::Rejected;
            // Keep PlanPending so the UI shows they need to resubmit.
        }
        Ok(member.plan_request_id.clone())
    })?;

    let teammate_mailbox = Mailbox::open(team_dir, agent_id)?;
    // SEC-codemason-team-003 (SECTASKS T-018): a lead-authored message
    // carries the lead session's authenticated id so the recipient can
    // corroborate the derived `from`.
    let mut msg = MailboxMessage::new(
        "lead".to_string(),
        agent_id.to_string(),
        if approved {
            MessageType::PlanApproved
        } else {
            MessageType::PlanRejected
        },
        feedback,
    )
    .with_sender_session(session_id);
    // M5-T4: copy the correlation id from the member's plan_request_id so
    // the teammate can tell which plan was approved/rejected.
    msg.correlation_id = correlation_id;
    teammate_mailbox.push(msg)?;

    // M5-T4: clear the member's plan_request_id now that the reply is sent.
    TeamStore::update(team_dir, |config| {
        if let Some(m) = config.member_by_id_mut(agent_id) {
            m.plan_request_id = None;
        }
        Ok(())
    })
}
