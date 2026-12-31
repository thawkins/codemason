//! A process whose model answers a team of a workflow: the leader and each
//! teammate have replies of their own, whatever order their requests come in.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use codemason_agent::Config;
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::storage::Storage;
use codemason_storage::WorkflowPartRow;
use serde_json::{Value, json};

use super::workflow_world::{
    ScriptedProvider, ScriptedReply, World, flow, folder, open_with_config, with_agents,
};

/// What the leader says last.
pub const SUMMARY: &str = "all is well";

pub fn is_leader(request: &ChatRequest) -> bool {
    format!("{:?}", request.messages).contains("for one step of a workflow")
}

pub fn call(name: &'static str, args: &Value) -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name,
        args: args.to_string(),
    }
}

/// `reply` with the team of the request where a call has an empty `team_name`: a
/// script is written before the run gives the team its name.
fn in_team(request: &str, reply: ScriptedReply) -> ScriptedReply {
    let ScriptedReply::ToolCallNamed { name, args } = reply else {
        return reply;
    };
    let is_of_name = |c: &char| c.is_ascii_alphanumeric() || *c == '-';
    let team: String = match request.find("wf-") {
        Some(at) => request[at..].chars().take_while(is_of_name).collect(),
        None => String::new(),
    };
    let args = args.replace(r#""team_name":"""#, &format!(r#""team_name":"{team}""#));
    ScriptedReply::ToolCallNamed { name, args }
}

/// The replies of a leader and, by name, of teammates whose prompt has `ROLE <name>`.
/// After them the leader says [`SUMMARY`] and a teammate `done`.
#[derive(Default)]
pub struct Script {
    pub leader: Vec<ScriptedReply>,
    pub teammates: Vec<(&'static str, Vec<ScriptedReply>)>,
    /// Whether the model is the billed provider and not `ollama`, which is free.
    pub billed: bool,
}

impl Script {
    pub fn provider(self) -> ScriptedProvider {
        let billed = self.billed;
        let leader = Mutex::new(self.leader.into_iter());
        let teammates: HashMap<_, _> = (self.teammates.into_iter())
            .map(|(name, replies)| (format!("ROLE {name}"), Mutex::new(replies.into_iter())))
            .collect();
        let next = move |request: &ChatRequest, text: &str| {
            let last = format!("{:?}", request.messages.last());
            if is_leader(request) && last.contains("you stopped calling tools") {
                // Asked for more than its short reply, which is no turn of the script.
                return ScriptedReply::TextOnly(SUMMARY);
            }
            if is_leader(request) {
                let next = leader.lock().unwrap().next();
                return next.unwrap_or(ScriptedReply::TextOnly(SUMMARY));
            }
            let own = teammates.iter().find(|(role, _)| text.contains(*role));
            let next = own.and_then(|(_, replies)| replies.lock().unwrap().next());
            next.unwrap_or(ScriptedReply::TextOnly("done"))
        };
        let answer = move |request: &ChatRequest| {
            let text = format!("{:?}", request.messages);
            // A teammate reads the name in its system prompt.
            let named = format!("{text}{:?}", request.system);
            in_team(&named, next(request, &text))
        };
        ScriptedProvider {
            answer: Some(Arc::new(answer)),
            billed,
            ..Default::default()
        }
    }
}

/// A process with `config` that has a project folder and may run `agents` at once.
pub fn team_world(config: &Value, script: Script, agents: usize) -> World {
    let config: Config = serde_json::from_value(config.clone()).unwrap();
    let rules = PermissionChecker::new(config.permission.clone());
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let w = open_with_config(folder(), script.provider(), storage, config);
    *w.processor.permission_checker.write() = rules;
    std::fs::create_dir_all(w.path(".codemason")).unwrap();
    with_agents(w, agents)
}

/// The entry of a blueprint that starts teammate `name`. The team that it names is
/// not the one it is used for.
pub fn spawn(name: &str, prompt: &str) -> Value {
    json!({ "tool": "team_spawn", "args": {
        "team_name": "of-the-file", "teammate_name": name, "agent_type": "general",
        "prompt": prompt,
    }})
}

/// [`spawn`] with the role that [`Script`] knows it by, and the task it gets.
pub fn member(name: &str, task: Option<&str>) -> Value {
    let mut entry = spawn(name, &format!("ROLE {name}"));
    if let Some(task) = task {
        entry["args"]["task_id"] = json!(task);
    }
    entry
}

/// Writes the blueprint `pair` to the project folder.
pub fn blueprint(w: &World, tasks: &Value, spawns: &Value) {
    blueprint_in(w.dir.path(), tasks, spawns);
}

/// [`blueprint`] in the project folder `folder`.
pub fn blueprint_in(folder: &Path, tasks: &Value, spawns: &Value) {
    let dir = folder.join(".codemason/blueprints/teams/pair");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("task-seed.json"), tasks.to_string()).unwrap();
    std::fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).unwrap();
}

/// A workflow whose step `team` runs the blueprint `pair`.
pub fn workflow(limits: &Value) -> Value {
    let team = json!({
        "type": "team", "blueprint": "pair", "context": "Look at the parser.",
        "model": "ollama/qwen3:latest",
    });
    let mut workflow = flow(json!({ "team": team }), json!([]));
    workflow["version"] = json!(2);
    workflow["limits"] = limits.clone();
    workflow
}

pub fn wait() -> ScriptedReply {
    call("team_wait", &json!({}))
}

/// The last reply of a leader that leads again later.
pub fn done() -> ScriptedReply {
    ScriptedReply::TextOnly(SUMMARY)
}

/// The name of the team of the first attempt.
pub fn team_of(run: &str) -> String {
    let short: String = run.chars().filter(|c| *c != '-').take(8).collect();
    format!("wf-{short}-1-1-team")
}

pub fn parts(w: &World, run: &str) -> Vec<WorkflowPartRow> {
    w.storage.workflow_part_results(run, "team", 1).unwrap()
}

/// Nothing is left of the team of `run`.
pub fn gone(w: &World, run: &str) {
    let left = std::fs::read_dir(w.path(".codemason/teams"));
    let left: Vec<_> = left.into_iter().flatten().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(w.processor.team_managers.get(&team_of(run)).is_none());
}
