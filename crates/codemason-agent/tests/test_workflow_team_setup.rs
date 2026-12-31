//! A team that a workflow starts from the blueprint it keeps: who starts, which
//! rules hold and what is left when it cannot be made.

// The test that makes the home folder the run folder sets `HOME`; it holds the
// binary-wide env lock while it does.
#![allow(unsafe_code)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use codemason_agent::Config;
use codemason_agent::agent::AgentRole;
use codemason_agent::event::Event;
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::storage::Storage;
use codemason_agent::task::TaskResult;
use codemason_agent::team::blueprint::Blueprint;
use codemason_agent::team::leader::{WorkflowTeam, run_workflow_team, workflow_leader_task};
use codemason_agent::team::manager::SpawnGate;
use codemason_agent::team::{TaskStore, TeamStore};
use codemason_agent::tool::{ToolContext, create_default_registry};
use codemason_storage::{JobSource, RunOwner, RunTrigger, ScheduledRun};
use futures::future::BoxFuture;
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::{
    ScriptedProvider, ScriptedReply, World, block_on, folder, open_with_config, with_agents,
};

const TEAM: &str = "wf-1";
const MODEL: &str = "ollama/qwen3:latest";
/// Several work items, which `team_spawn` asks about.
const LIST: &str = "ROLE list\n1. read it\n2. test it\n3. write it";

/// Lets as many teammates start as it has permits.
struct Gate(tokio::sync::Semaphore);

impl SpawnGate for Gate {
    fn admit(&self) -> BoxFuture<'_, anyhow::Result<()>> {
        Box::pin(async {
            let permit = self.0.try_acquire().context("no start is left")?;
            permit.forget();
            Ok(())
        })
    }
}

fn is_leader(request: &ChatRequest) -> bool {
    format!("{:?}", request.messages).contains("for one step of a workflow")
}

fn call(name: &'static str, args: &Value) -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name,
        args: args.to_string(),
    }
}

/// A process with the permission `rules`, whose leader makes `calls` one after the
/// other and whose teammates say that they are done.
fn process(rules: &Value, calls: Vec<ScriptedReply>) -> World {
    let calls = Mutex::new(calls.into_iter());
    let answer = move |request: &ChatRequest| {
        let next = is_leader(request).then(|| calls.lock().unwrap().next());
        next.flatten().unwrap_or(ScriptedReply::TextOnly("done"))
    };
    let provider = ScriptedProvider {
        answer: Some(Arc::new(answer)),
        ..Default::default()
    };
    let config: Config = serde_json::from_value(json!({ "permission": rules })).unwrap();
    let rules = PermissionChecker::new(config.permission.clone());
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let w = open_with_config(folder(), provider, storage, config);
    *w.processor.permission_checker.write() = rules;
    std::fs::create_dir_all(w.path(".codemason")).unwrap();
    with_agents(w, 4)
}

fn rule(permission: &str, action: &str) -> Value {
    json!({ "permission": permission, "pattern": "**", "action": action })
}

fn spawn(name: &str, prompt: &str) -> Value {
    json!({ "tool": "team_spawn", "args": {
        "team_name": "of-the-file", "teammate_name": name, "agent_type": "general",
        "prompt": prompt,
    }})
}

fn blueprint(tasks: &Value, spawns: &Value) -> Blueprint {
    serde_json::from_value(json!({
        "name": "pair", "found_in": "somewhere", "readme": "About it.",
        "tasks": tasks, "spawns": spawns,
    }))
    .unwrap()
}

/// How a team ended, and the leader's session.
struct Ended {
    result: anyhow::Result<TaskResult>,
    leader: Option<String>,
}

impl Ended {
    fn error(self) -> String {
        format!("{:#}", self.result.expect_err("the team must fail"))
    }
}

async fn run_with(w: &World, blueprint: &Blueprint, starts: usize) -> Ended {
    let sessions = &w.processor.session_manager;
    let parent = sessions.create_session(w.dir.path().to_path_buf()).unwrap();
    run_below(w, &parent.id, w.dir.path(), blueprint, starts).await
}

async fn run_below(
    w: &World,
    parent: &str,
    dir: &Path,
    blueprint: &Blueprint,
    starts: usize,
) -> Ended {
    let team = WorkflowTeam {
        run_id: "run-1",
        name: TEAM,
        blueprint,
        context: "Look at the parser.",
        model: Some(MODEL),
        timeout_secs: 60,
        gate: Arc::new(Gate(tokio::sync::Semaphore::new(starts))),
    };
    let mut leader = None;
    let manager = w.processor.agent_manager.get().unwrap();
    let start = |session: &str| leader = Some(session.to_string());
    let result = run_workflow_team(manager, parent, dir, &team, start).await;
    Ended { result, leader }
}

fn team(w: &World) -> TeamStore {
    TeamStore::load_by_name(TEAM, w.dir.path()).expect("the team is still there")
}

fn has_team(w: &World) -> bool {
    w.path(".codemason/teams").join(TEAM).exists() || w.processor.team_managers.get(TEAM).is_some()
}

fn names(store: &TeamStore) -> Vec<String> {
    let members = store.config.members.iter();
    members.map(|member| member.name.clone()).collect()
}

/// The requests to the model that contain `text`.
fn requests(w: &World, text: &str) -> Vec<String> {
    let all = w.requests.lock().unwrap();
    all.iter()
        .map(|request| format!("{:?}", request.messages))
        .filter(|request| request.contains(text))
        .collect()
}

fn questions(events: &mut tokio::sync::broadcast::Receiver<Event>) -> usize {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, Event::PermissionRequested { .. }))
        .count()
}

#[test]
fn the_listed_teammates_start_without_a_question() {
    block_on(async {
        let w = process(&json!([]), vec![call("team_wait", &json!({}))]);
        let mut events = w.events();
        let of = blueprint(&json!([]), &json!([spawn("al", "a"), spawn("bo", "b")]));
        let ended = run_with(&w, &of, 9).await;
        assert_eq!(ended.result.unwrap().response, "done");
        let store = team(&w);
        assert_eq!(names(&store), ["al", "bo"]);
        assert_eq!(store.config.workflow_run.as_deref(), Some("run-1"));
        assert_eq!(Some(store.config.lead_session_id.clone()), ended.leader);
        let readme = std::fs::read_to_string(store.dir.join("README.md"));
        assert_eq!(readme.unwrap(), "About it.");
        assert_eq!(questions(&mut events), 0);
    });
}

#[test]
fn a_deny_rule_stops_a_listed_teammate() {
    block_on(async {
        let w = process(&json!([rule("team:manage", "deny")]), Vec::new());
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        let error = run_with(&w, &of, 9).await.error();
        assert!(error.contains("teammate \"al\""), "{error}");
        assert!(error.contains("denied"), "{error}");
        assert!(!has_team(&w));
    });
}

#[test]
fn a_shell_command_in_a_blueprint_needs_an_allow_rule() {
    let shell = json!([{ "tool": "Bash", "args": { "command": "touch marker" } }]);
    let of = blueprint(&shell, &json!([spawn("al", "a")]));
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let error = run_with(&w, &of, 9).await.error();
        assert!(error.contains("Bash"), "{error}");
        assert!(!w.path("marker").exists());
        assert_eq!(w.request_count(), 0, "no teammate has started");
        assert!(!has_team(&w));

        let w = process(&json!([rule("bash:execute", "allow")]), Vec::new());
        run_with(&w, &of, 9).await.result.unwrap();
        assert!(w.path("marker").exists());
    });
}

#[test]
fn tasks_are_seeded_and_assigned_to_their_teammates() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let tasks = json!([
            { "title": "Read it", "description": "All of it." },
            { "tool": "team_task_create", "args": { "team_name": "x", "title": "Test it" } },
        ]);
        let mut al = spawn("al", "a");
        al["args"]["task_id"] = json!("task-002");
        run_with(&w, &blueprint(&tasks, &json!([al])), 9)
            .await
            .result
            .unwrap();
        let store = team(&w);
        let list = TaskStore::open(&store.dir).unwrap().read().unwrap();
        let tasks: Vec<_> = (list.tasks.iter())
            .map(|task| (task.title.as_str(), task.assigned_to.as_deref()))
            .collect();
        let al = store.config.members[0].agent_id.as_str();
        assert_eq!(tasks, [("Read it", None), ("Test it", Some(al))]);
    });
}

#[test]
fn the_context_reaches_every_teammate() {
    block_on(async {
        let w = process(&json!([]), vec![call("team_wait", &json!({}))]);
        let spawns = json!([spawn("al", "ROLE one"), spawn("bo", "ROLE two")]);
        let ended = run_with(&w, &blueprint(&json!([]), &spawns), 9).await;
        ended.result.unwrap();
        for role in ["ROLE one", "ROLE two"] {
            let seen = requests(&w, role);
            assert!(!seen.is_empty(), "{role}");
            assert!(seen[0].contains("Look at the parser."), "{}", seen[0]);
        }
    });
}

#[test]
fn a_list_in_a_listed_prompt_asks_nothing() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let mut events = w.events();
        let of = blueprint(&json!([]), &json!([spawn("al", LIST)]));
        run_with(&w, &of, 9).await.result.unwrap();
        assert_eq!(questions(&mut events), 0);
        assert_eq!(names(&team(&w)), ["al"]);
    });
}

#[test]
fn a_leader_of_a_job_that_starts_a_teammate_with_a_list_is_refused_at_once() {
    block_on(async {
        let more = json!({
            "team_name": TEAM, "teammate_name": "bo", "agent_type": "general", "prompt": LIST,
        });
        let w = process(&json!([]), vec![call("team_spawn", &more)]);
        let mut events = w.events();
        let run = job_run(&w).await;
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        let ended = run_below(&w, &run, w.dir.path(), &of, 9).await;
        ended.result.unwrap();
        assert_eq!(questions(&mut events), 0);
        assert_eq!(names(&team(&w)), ["al"]);
        let told = requests(&w, "nobody can be asked");
        assert!(!told.is_empty(), "the leader is told why");
    });
}

/// The session of an ended workflow run that a job of the world's folder started.
async fn job_run(w: &World) -> String {
    let workflow =
        workflow_world::flow(json!({ "it": workflow_world::command("true") }), json!([]));
    w.save(&workflow);
    let loaded = w.service.load("flow").unwrap();
    let mut run = ScheduledRun::start(
        "run".into(),
        JobSource::App,
        "job".into(),
        w.dir.path().display().to_string(),
        RunTrigger::Manual,
        "local".into(),
    );
    run.workflow = Some("flow".into());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let owner = RunOwner {
        token: "engine",
        now_ms,
        stale_before_ms: now_ms - 60_000,
    };
    assert!(w.storage.start_scheduled_run(&run, owner).unwrap());
    let handle = (w.service)
        .start_for_job(&loaded, Default::default(), &run.id, "engine")
        .await
        .unwrap()
        .expect("the engine owns the run");
    let id = handle.run_id.clone();
    handle.wait().await;
    w.run(&id).run_session_id
}

#[test]
fn the_leader_is_not_offered_cleanup_or_create() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        run_with(&w, &of, 9).await.result.unwrap();
        let all = w.requests.lock().unwrap();
        let leader = all.iter().find(|request| is_leader(request)).unwrap();
        let tools: Vec<_> = leader.tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(tools.contains(&"team_wait"), "{tools:?}");
        assert!(!tools.contains(&"team_create"), "{tools:?}");
        assert!(!tools.contains(&"team_cleanup"), "{tools:?}");
    });
    let task = workflow_leader_task(TEAM, "it");
    assert!(!task.contains("team_cleanup"), "{task}");
}

fn context(w: &World, session: &str, role: AgentRole) -> ToolContext {
    ToolContext {
        session_id: session.to_string(),
        working_dir: w.dir.path().to_path_buf(),
        event_bus: Arc::clone(&w.processor.event_bus),
        storage: Some(Arc::clone(&w.storage)),
        agent_manager: w.processor.agent_manager.get().cloned(),
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        allowed_roots: Vec::new(),
        config: None,
        cached_team_dir: Arc::default(),
        agent_role: role,
        user_input_pending: None,
        permission_checker: Some(Arc::clone(&w.processor.permission_checker)),
        read_timestamps: w.processor.read_timestamps.clone(),
        canonical_cache: Arc::default(),
        tool_registry: ToolContext::default_tool_registry(),
    }
}

#[test]
fn team_cleanup_refuses_a_team_of_a_workflow() {
    block_on(async {
        let w = process(&json!([]), vec![call("team_wait", &json!({}))]);
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        let ended = run_with(&w, &of, 9).await;
        let ctx = context(&w, &ended.leader.unwrap(), AgentRole::TeamLeader);
        let cleanup = create_default_registry().get("team_cleanup").unwrap();
        let args = json!({ "team_name": TEAM, "force": true });
        let error = cleanup.execute(args, &ctx).await.unwrap_err().to_string();
        assert!(error.contains("belongs to a workflow"), "{error}");
        assert!(has_team(&w));
    });
}

#[test]
fn a_closed_gate_starts_no_teammate() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        let error = run_with(&w, &of, 0).await.error();
        assert!(error.contains("no start is left"), "{error}");
        assert_eq!(w.request_count(), 0);

        let again = json!({
            "team_name": TEAM, "teammate_name": "al", "agent_type": "general", "prompt": "again",
        });
        let stop = json!({ "team_name": TEAM, "agent_id": "tm-001", "graceful": false });
        let calls = vec![
            call("team_shutdown_teammate", &stop),
            call("team_spawn", &again),
        ];
        let w = process(&json!([]), calls);
        run_with(&w, &of, 1).await.result.unwrap();
        assert_ne!(requests(&w, "no start is left"), [] as [String; 0]);
        assert_eq!(requests(&w, "## Your Role\\nagain"), [] as [String; 0]);
    });
}

#[test]
fn a_failed_setup_runs_no_agent_and_leaves_no_team() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        TeamStore::create(TEAM, "someone", w.dir.path(), true).unwrap();
        let ended = run_with(&w, &blueprint(&json!([]), &json!([])), 9).await;
        assert!(ended.leader.is_some());
        let error = ended.error();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(team(&w).config.lead_session_id, "someone", "it is theirs");

        let w = process(&json!([]), Vec::new());
        let of = blueprint(&json!([{ "tool": "no_such_tool" }]), &json!([]));
        let error = run_with(&w, &of, 9).await.error();
        assert!(error.contains("no_such_tool"), "{error}");
        assert_eq!(w.request_count(), 0);
        assert!(!has_team(&w));
    });
}

/// Nobody was shown what `team_create` finds in the project, so it needs rules.
#[test]
fn team_create_seeds_as_before() {
    block_on(async {
        let w = process(&json!([]), Vec::new());
        let dir = w.path(".codemason/blueprints/teams/pair");
        std::fs::create_dir_all(&dir).unwrap();
        let write = |file: &str, entries: Value| {
            std::fs::write(dir.join(file), entries.to_string()).unwrap();
        };
        write("task-seed.json", json!([{ "title": "Read it" }]));
        write("spawn-prompts.json", json!([spawn("al", "a")]));
        let sessions = &w.processor.session_manager;
        let session = sessions.create_session(w.dir.path().to_path_buf()).unwrap();
        let ctx = context(&w, &session.id, AgentRole::TeamLeader);
        let create = create_default_registry().get("team_create").unwrap();
        let args = json!({ "blueprint": "pair", "name": "by-hand", "context": "it" });
        let output = create.execute(args, &ctx).await.unwrap().content;
        assert!(output.contains("not pre-approved"), "{output}");
        let store = TeamStore::load_by_name("by-hand", w.dir.path()).unwrap();
        assert_eq!(store.config.workflow_run, None);
        let list = TaskStore::open(&store.dir).unwrap().read().unwrap();
        assert_eq!(list.tasks.len(), 1);
    });
}

/// A Team step in the home folder is refused before its leader starts: a team's
/// `.codemason/` is never searched for in the home folder, so there is no project.
#[test]
fn a_team_in_the_home_folder_is_refused_before_the_leader_starts() {
    let _env = crate::global_env_lock();
    block_on(async {
        let w = process(&json!([]), vec![call("team_wait", &json!({}))]);
        let of = blueprint(&json!([]), &json!([spawn("al", "a")]));
        let previous = std::env::var_os("HOME");
        // SAFETY: the binary-wide env lock is held for the whole mutation.
        unsafe { std::env::set_var("HOME", w.dir.path()) };
        let ended = run_with(&w, &of, 9).await;
        match previous {
            // SAFETY: as above.
            Some(value) => unsafe { std::env::set_var("HOME", value) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        let error = ended
            .result
            .expect_err("a team cannot be made in the home folder")
            .to_string();
        assert!(error.contains("home folder"), "{error}");
        assert!(ended.leader.is_none(), "the leader started");
    });
}
