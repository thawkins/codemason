//! The `trigger_add` tool: create a dynamic trigger rule (FR-002).
//!
//! A rule is `when <condition>, <prompt>`: the background poller in
//! `codemason-app-core` checks the condition on each tick and, on a
//! false-to-true edge, runs the prompt as a background agent under the
//! session that created the rule. Conditions are checkable only (see
//! [`crate::trigger::condition`]); a `command ... succeeds` condition must
//! already be allowed by the bash permission rules, because it later runs
//! with nobody watching.
//!
//! Rules run unattended, so the feature is opt-in
//! (`"piegap": { "triggers": true }`, with `trigger.enabled` as a kill
//! switch) and the tool's permission category, `trigger:write`, asks the user
//! by default. The same validation backs `/triggers add` through
//! [`validate_trigger_request`].

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolOutput};
use crate::permission::{PermissionAction, PermissionChecker};
use crate::trigger::condition::{TriggerCondition, parse_condition};
use crate::trigger::dynamic::parse_trigger_request;
use codemason_types::trigger::TriggerRule;

/// Whether dynamic trigger rules are switched on: `piegap.triggers` opts in
/// and `trigger.enabled` can still turn them off.
///
/// # Arguments
///
/// * `config` - the effective configuration.
pub fn triggers_enabled(config: &codemason_config::Config) -> bool {
    config.piegap.triggers && config.trigger.is_enabled()
}

/// Validate a `when <condition>, <prompt>` request and build its rule.
///
/// # Arguments
///
/// * `request` - the request text.
/// * `repeat` - keep the rule armed after it fires.
/// * `promote_to_chat` - show the run's reply in the owning session's chat.
/// * `config` - the effective configuration (the opt-in gate).
/// * `checker` - the bash permission rules a command condition must pass.
///
/// # Returns
///
/// The new rule, not yet stored.
///
/// # Errors
///
/// When triggers are off, the request or its condition does not parse, or a
/// command condition is not already allowed.
pub fn validate_trigger_request(
    request: &str,
    repeat: bool,
    promote_to_chat: bool,
    config: &codemason_config::Config,
    checker: &PermissionChecker,
) -> Result<TriggerRule> {
    if !triggers_enabled(config) {
        bail!(
            "trigger rules are off; turn them on with \"piegap\": {{ \"triggers\": true }} \
             in codemason.json (piegap.triggers)"
        );
    }
    let parsed = parse_trigger_request(request)?;
    if let TriggerCondition::CommandSucceeds(command) = parse_condition(&parsed.condition)? {
        if checker.check("bash:execute", &command) != PermissionAction::Allow {
            bail!(
                "the command '{command}' is not allowed by your bash permission rules; \
                 a trigger runs it unattended, so allow it first"
            );
        }
    }
    let mut rule = TriggerRule::new(parsed.condition, parsed.action);
    rule.fire_once = !repeat;
    rule.promote_to_chat = promote_to_chat;
    Ok(rule)
}

/// Create a dynamic trigger rule for the calling session.
pub struct TriggerAddTool;

#[async_trait::async_trait]
impl Tool for TriggerAddTool {
    fn name(&self) -> &'static str {
        "trigger_add"
    }

    fn description(&self) -> &'static str {
        "Create a trigger rule that runs a prompt as a background agent when a condition \
         becomes true. REQUIRED: 'request' of the form 'when <condition>, <prompt>'. The \
         condition must be one of: '<path> exists', '<path> changes', or \
         'command <cmd> succeeds' (the command must already be allowed by the bash \
         permission rules). Paths are relative to the working directory. Rules fire once \
         unless 'repeat' is true, and are checked about every 30 seconds. Set \
         'promote_to_chat' to show the run's reply in this chat."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "request": {
                    "type": "string",
                    "description": "'when <condition>, <prompt>', e.g. 'when build.done exists, run cargo test'."
                },
                "repeat": {
                    "type": "boolean",
                    "description": "Fire on every false-to-true change instead of once. Default false."
                },
                "promote_to_chat": {
                    "type": "boolean",
                    "description": "Show the run's final reply in this chat. Default false."
                }
            },
            "required": ["request"],
            "additionalProperties": false
        })
    }

    fn permission_category(&self) -> &'static str {
        "trigger:write"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let request = input["request"]
            .as_str()
            .context("missing required parameter 'request'")?;
        let repeat = input["repeat"].as_bool().unwrap_or(false);
        let promote_to_chat = input["promote_to_chat"].as_bool().unwrap_or(false);
        let storage = ctx
            .storage
            .as_ref()
            .context("trigger rules need session storage")?;
        let config = ctx.config.clone().unwrap_or_default();
        // Validation is synchronous, so the read guard is never held across
        // an await. With no checker every command is "ask", i.e. refused.
        let rule = match ctx.permission_checker.as_ref() {
            Some(checker) => validate_trigger_request(
                request,
                repeat,
                promote_to_chat,
                &config,
                &checker.read(),
            )?,
            None => validate_trigger_request(
                request,
                repeat,
                promote_to_chat,
                &config,
                &PermissionChecker::new(Vec::new()),
            )?,
        };
        let max = config.trigger.max_rules;
        if storage.count_trigger_rules_for(&ctx.session_id)? >= max {
            bail!(
                "this session already has the maximum of {max} trigger rules (trigger.max_rules)"
            );
        }
        storage.insert_trigger_rule(&ctx.session_id, &rule)?;
        let mode = if rule.fire_once {
            "once"
        } else {
            "on every change"
        };
        Ok(ToolOutput {
            content: format!(
                "Trigger {} created: when {}, {} (fires {mode}).",
                rule.id, rule.condition, rule.action
            ),
            metadata: Some(json!({
                "id": rule.id.as_str(),
                "condition": rule.condition,
                "action": rule.action,
                "fire_once": rule.fire_once,
                "promote_to_chat": rule.promote_to_chat,
            })),
        })
    }
}
