//! The session processor binds a `TeamManager` for the team its session leads
//! (review P0-5). Before, only the TUI created one, so `team_spawn` in `run`,
//! `serve` and ACP mode never started a teammate.

use std::sync::Arc;

use codemason_agent::agent::ModelRef;
use codemason_agent::event::EventBus;
use codemason_agent::task::AgentManager;
use codemason_agent::team::TeamStore;
use codemason_agent::tool::TeamContext;

#[path = "manager_support/mod.rs"]
mod manager_support;
use manager_support::stub_processor;

fn model() -> ModelRef {
    ModelRef {
        provider_id: "stub".to_string(),
        model_id: "stub-model".to_string(),
    }
}

/// A processor with an `AgentManager` wired (as every entry point does) and a
/// team `bind-a` led by session `lead-sess` in a fresh workspace.
fn fixture() -> (
    Arc<codemason_agent::session::processor::SessionProcessor>,
    tempfile::TempDir,
) {
    let bus = Arc::new(EventBus::new(64));
    let processor = stub_processor(bus.clone());
    let agents = Arc::new(AgentManager::new(bus, Arc::clone(&processor), 4, 300));
    assert!(processor.agent_manager.set(agents).is_ok());
    let tmp = crate::test_temp_dir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join(".codemason")).expect(".codemason");
    TeamStore::create("bind-a", "lead-sess", tmp.path(), true).expect("create team");
    (processor, tmp)
}

fn lead() -> TeamContext {
    TeamContext {
        team_name: "bind-a".to_string(),
        agent_id: "lead".to_string(),
        is_lead: true,
    }
}

#[tokio::test]
async fn test_team_binding_lead_session_gets_a_manager() {
    let (processor, tmp) = fixture();
    assert!(processor.team_managers.all().is_empty());
    processor.ensure_team_manager(Some(&lead()), tmp.path(), &model());
    let manager = processor
        .team_managers
        .get("bind-a")
        .expect("manager bound");
    assert_eq!(manager.team_name, "bind-a");
    manager.shutdown_all().await.expect("shutdown");
}

#[tokio::test]
async fn test_team_binding_teammate_or_no_team_binds_nothing() {
    let (processor, tmp) = fixture();
    processor.ensure_team_manager(None, tmp.path(), &model());
    let teammate = TeamContext {
        is_lead: false,
        agent_id: "tm-001".to_string(),
        ..lead()
    };
    processor.ensure_team_manager(Some(&teammate), tmp.path(), &model());
    assert!(processor.team_managers.all().is_empty());
}

#[tokio::test]
async fn test_team_binding_without_agent_manager_is_a_no_op() {
    let bus = Arc::new(EventBus::new(64));
    let processor = stub_processor(bus);
    let tmp = crate::test_temp_dir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join(".codemason")).expect(".codemason");
    TeamStore::create("bind-a", "lead-sess", tmp.path(), true).expect("create team");
    processor.ensure_team_manager(Some(&lead()), tmp.path(), &model());
    assert!(processor.team_managers.all().is_empty());
}

#[tokio::test]
async fn test_team_binding_leaves_a_disbanded_team_unbound() {
    // A teardown marks the team `Disbanded` before it removes the directory.
    // Binding a manager for it here would start a watchdog and a spawn
    // reconciler over a tree that is being deleted.
    let (processor, tmp) = fixture();
    let mut store = TeamStore::load_by_name("bind-a", tmp.path()).expect("load");
    store.config.status = codemason_agent::team::TeamStatus::Disbanded;
    store.save().expect("persist disbanded status");

    processor.ensure_team_manager(Some(&lead()), tmp.path(), &model());
    assert!(
        processor.team_managers.get("bind-a").is_none(),
        "a disbanded team must not get a manager"
    );
}

// -- Rebinding (review P0-4) -------------------------------------------------

use codemason_agent::team::{Mailbox, MemberStatus, MessageType, TeamManager, TeamMember};
use codemason_agent::tool::{TeamManagerInterface, Tool, ToolContext};

/// A manager over a fresh team `name`, led by `lead-sess`, in `workspace`.
fn manager_for(
    processor: &Arc<codemason_agent::session::processor::SessionProcessor>,
    workspace: &std::path::Path,
    name: &str,
) -> Arc<TeamManager> {
    let store = TeamStore::create(name, "lead-sess", workspace, true).expect("create team");
    TeamManager::new(
        name,
        "lead-sess",
        store.dir.clone(),
        Arc::clone(processor),
        Arc::new(EventBus::new(16)),
    )
    .into_arc()
}

#[tokio::test]
async fn test_team_binding_rebinds_from_a_cleaned_up_team() {
    let (processor, tmp) = fixture();
    let first = manager_for(&processor, tmp.path(), "first");
    assert!(processor.team_managers.bind(Arc::clone(&first)).is_ok());
    std::fs::remove_dir_all(&first.team_dir).expect("cleanup first");

    processor.ensure_team_manager(Some(&lead()), tmp.path(), &model());
    assert!(processor.team_managers.get("first").is_none(), "pruned");
    assert!(processor.team_managers.get("bind-a").is_some());
}

#[tokio::test]
async fn test_team_binding_keeps_a_live_manager_of_another_team() {
    // One processor serves many teams: binding a second team must not
    // displace a live manager of another team.
    let (processor, tmp) = fixture();
    let other = manager_for(&processor, tmp.path(), "other");
    assert!(processor.team_managers.bind(Arc::clone(&other)).is_ok());

    processor.ensure_team_manager(Some(&lead()), tmp.path(), &model());
    let kept = processor.team_managers.get("other").expect("kept");
    assert!(Arc::ptr_eq(&kept, &other));
    assert!(processor.team_managers.get("bind-a").is_some());
}

#[tokio::test]
async fn test_team_binding_spawn_into_another_team_is_refused() {
    let (processor, tmp) = fixture();
    let other = manager_for(&processor, tmp.path(), "other");
    let err = other
        .spawn_teammate(
            "bind-a",
            "bob",
            "general",
            "one thing",
            None,
            None,
            tmp.path(),
            codemason_agent::team::MemoryScope::None,
        )
        .await
        .expect_err("wrong team refused");
    assert!(
        err.to_string().contains("bound to team 'other'"),
        "err: {err}"
    );
    let roster = TeamStore::load(&other.team_dir)
        .expect("load")
        .config
        .members;
    assert!(roster.is_empty(), "nothing written into the bound team");
}

#[tokio::test]
async fn test_team_binding_shutdown_tool_ignores_a_manager_of_another_team() {
    let (processor, tmp) = fixture();
    // `bind-a` has a working teammate tm-001; the bound runtime drives `other`,
    // which has its own tm-001.
    let a_dir = TeamStore::load_by_name("bind-a", tmp.path())
        .expect("a")
        .dir;
    let other = manager_for(&processor, tmp.path(), "other");
    for dir in [&a_dir, &other.team_dir] {
        TeamStore::update(dir, |c| {
            let mut m = TeamMember::new("worker", "tm-001", "general");
            m.status = MemberStatus::Working;
            c.members.push(m);
            Ok(())
        })
        .expect("add member");
    }

    let ctx = ToolContext {
        session_id: "lead-sess".to_string(),
        working_dir: tmp.path().to_path_buf(),
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: Some(Arc::new(lead())),
        team_manager: Some(Arc::clone(&other) as Arc<dyn TeamManagerInterface>),
        code_index: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        bg_service: None,
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        allowed_roots: Vec::new(),
    };
    codemason_agent::tool::team_shutdown_teammate::TeamShutdownTeammateTool
        .execute(
            serde_json::json!({"team_name": "bind-a", "teammate": "tm-001"}),
            &ctx,
        )
        .await
        .expect("shutdown");

    let status = |dir: &std::path::Path| {
        TeamStore::load(dir)
            .expect("load")
            .config
            .member_by_id("tm-001")
            .map(|m| m.status)
    };
    assert_eq!(
        status(&a_dir),
        Some(MemberStatus::ShuttingDown),
        "named team's member"
    );
    assert_eq!(
        status(&other.team_dir),
        Some(MemberStatus::Working),
        "other team untouched"
    );
    let inbox = Mailbox::open(&a_dir, "tm-001")
        .expect("open")
        .peek_unread()
        .expect("peek");
    assert!(
        inbox
            .iter()
            .any(|m| m.message_type == MessageType::ShutdownRequest),
        "the shutdown request is delivered on the disk-only path"
    );
}

// -- Team created mid-turn ---------------------------------------------------
//
// A background team-leader runs its whole job in one turn, so the team
// context resolved at turn start is `None` for every step after its own
// `team_create`. A step that calls a team tool must re-read it, or the team's
// runtime is never bound and every `team_spawn` fails.

#[tokio::test]
async fn test_team_binding_step_context_sees_a_team_created_mid_turn() {
    let (processor, tmp) = fixture();
    let ctx = processor.step_team_context(None, "lead-sess", tmp.path(), ["team_spawn"]);
    let tc = ctx.expect("team created after turn start is resolved");
    assert_eq!(tc.team_name, "bind-a");
    assert!(tc.is_lead);

    processor.ensure_team_manager(Some(&tc), tmp.path(), &model());
    let manager = processor.team_managers.get("bind-a").expect("bound");
    manager.shutdown_all().await.expect("shutdown");
}

#[tokio::test]
async fn test_team_binding_step_context_keeps_turn_context_without_team_tools() {
    let (processor, tmp) = fixture();
    let ctx = processor.step_team_context(None, "lead-sess", tmp.path(), ["bash", "read"]);
    assert!(ctx.is_none(), "no team tool in the step: no disk read");
}
