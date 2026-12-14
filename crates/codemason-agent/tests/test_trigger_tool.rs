//! Tests for the `trigger_add` tool (FR-002): the opt-in gate, storing a
//! rule for the calling session, repeat/fire-once, refusing a command
//! condition the bash rules do not allow, `max_rules`, and its permission
//! category (so the user is asked before an agent plants a rule).

use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::permission::{
    Permission, PermissionAction, PermissionChecker, PermissionRule,
};
use codemason_agent::storage::Storage;
use codemason_agent::tool::trigger::TriggerAddTool;
use codemason_agent::tool::{Tool, ToolContext};
use serde_json::json;

/// A config with the trigger gate on (`piegap.triggers`) and `max_rules`.
fn gated_config(on: bool, max_rules: usize) -> codemason_config::Config {
    let mut config = codemason_config::Config::default();
    config.piegap.triggers = on;
    config.trigger.max_rules = max_rules;
    config
}

/// A tool context for session `s1` with `config` and `checker`.
fn ctx(
    storage: Arc<Storage>,
    config: codemason_config::Config,
    checker: PermissionChecker,
) -> ToolContext {
    ToolContext {
        session_id: "s1".to_string(),
        working_dir: PathBuf::from("/test/project-trigger"),
        event_bus: Arc::new(EventBus::new(16)),
        storage: Some(storage),
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: Some(Arc::new(config)),
        allowed_roots: Vec::new(),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: Some(Arc::new(parking_lot::RwLock::new(checker))),
        tool_registry: ToolContext::default_tool_registry(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

/// A fresh in-memory store.
fn storage() -> Arc<Storage> {
    Arc::new(Storage::open_in_memory().expect("storage"))
}

#[tokio::test]
async fn test_trigger_add_refuses_when_gate_off() {
    let store = storage();
    let ctx = ctx(
        store.clone(),
        gated_config(false, 10),
        PermissionChecker::new(vec![]),
    );
    let err = TriggerAddTool
        .execute(json!({"request": "when a.done exists, run tests"}), &ctx)
        .await
        .expect_err("the gate is off");
    assert!(err.to_string().contains("piegap.triggers"), "{err}");
    assert_eq!(store.count_trigger_rules_for("s1").expect("count"), 0);
}

#[tokio::test]
async fn test_trigger_add_stores_rule_for_session() {
    let store = storage();
    let ctx = ctx(
        store.clone(),
        gated_config(true, 10),
        PermissionChecker::new(vec![]),
    );
    TriggerAddTool
        .execute(json!({"request": "when a.done exists, run tests"}), &ctx)
        .await
        .expect("rule added");
    let rows = store.list_trigger_rules_for("s1").expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rule.condition, "a.done exists");
    assert_eq!(rows[0].rule.action, "run tests");
    assert!(rows[0].rule.fire_once);
    assert!(!rows[0].rule.promote_to_chat);
}

#[tokio::test]
async fn test_trigger_add_repeat_sets_fire_once_false() {
    let store = storage();
    let ctx = ctx(
        store.clone(),
        gated_config(true, 10),
        PermissionChecker::new(vec![]),
    );
    TriggerAddTool
        .execute(
            json!({"request": "when a.log changes, summarise it", "repeat": true,
                   "promote_to_chat": true}),
            &ctx,
        )
        .await
        .expect("rule added");
    let row = &store.list_trigger_rules_for("s1").expect("list")[0];
    assert!(!row.rule.fire_once);
    assert!(row.rule.promote_to_chat);
}

#[tokio::test]
async fn test_trigger_add_rejects_unallowed_command() {
    let store = storage();
    let request = json!({"request": "when command make check succeeds, deploy"});
    let refused = ctx(
        store.clone(),
        gated_config(true, 10),
        PermissionChecker::new(vec![]),
    );
    let err = TriggerAddTool
        .execute(request.clone(), &refused)
        .await
        .expect_err("make check is not allowed");
    assert!(err.to_string().contains("make check"), "{err}");

    let allowed = ctx(
        store.clone(),
        gated_config(true, 10),
        PermissionChecker::new(vec![PermissionRule {
            permission: Permission::Bash,
            // The bash tool checks a rule against the command's name.
            pattern: Some("make".to_string()),
            action: PermissionAction::Allow,
        }]),
    );
    TriggerAddTool
        .execute(request, &allowed)
        .await
        .expect("an allowed command is accepted");
    assert_eq!(store.count_trigger_rules_for("s1").expect("count"), 1);
}

#[tokio::test]
async fn test_trigger_add_rejects_free_text_condition() {
    let store = storage();
    let ctx = ctx(
        store.clone(),
        gated_config(true, 10),
        PermissionChecker::new(vec![]),
    );
    let err = TriggerAddTool
        .execute(
            json!({"request": "when the build looks done, run tests"}),
            &ctx,
        )
        .await
        .expect_err("not a checkable condition");
    assert!(err.to_string().contains("<path> exists"), "{err}");
}

#[tokio::test]
async fn test_trigger_add_enforces_max_rules() {
    let store = storage();
    let ctx = ctx(
        store.clone(),
        gated_config(true, 1),
        PermissionChecker::new(vec![]),
    );
    TriggerAddTool
        .execute(json!({"request": "when a exists, one"}), &ctx)
        .await
        .expect("first rule");
    let err = TriggerAddTool
        .execute(json!({"request": "when b exists, two"}), &ctx)
        .await
        .expect_err("over max_rules");
    assert!(err.to_string().contains('1'), "{err}");
    assert_eq!(store.count_trigger_rules_for("s1").expect("count"), 1);
}

#[test]
fn test_trigger_add_permission_category_is_trigger_write() {
    assert_eq!(TriggerAddTool.name(), "trigger_add");
    assert_eq!(TriggerAddTool.permission_category(), "trigger:write");
    assert_eq!(
        PermissionChecker::new(vec![]).check("trigger:write", "*"),
        PermissionAction::Ask,
        "with no rule the user is asked before a rule is planted"
    );
}

/// A sub-agent run has no user to approve a rule, so `trigger_add` is kept
/// off its tool surface and denied at dispatch, like `AskUserQuestion`:
/// an unattended run (including a fired trigger's own run) can never plant
/// a rule.
#[test]
fn test_trigger_add_is_not_available_to_sub_agents() {
    assert!(codemason_agent::session::permissions::is_interactive_tool(
        "trigger_add"
    ));
}
