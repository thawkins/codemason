//! A process whose model answers a team of a workflow: the leader and each
//! teammate have replies of their own, whatever order their requests come in.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use codemason_agent::Config;
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::storage::Storage;
use serde_json::{Value, json};

use super::workflow_world::{
    ScriptedProvider, ScriptedReply, World, folder, open_with_config, with_agents,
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
}

impl Script {
    pub fn provider(self) -> ScriptedProvider {
        let leader = Mutex::new(self.leader.into_iter());
        let teammates: HashMap<_, _> = (self.teammates.into_iter())
            .map(|(name, replies)| (format!("ROLE {name}"), Mutex::new(replies.into_iter())))
            .collect();
        let next = move |request: &ChatRequest, text: &str| {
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
