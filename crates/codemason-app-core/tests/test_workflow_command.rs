//! `/workflow` tests: the replies, and how a run reaches the session showing it.
//!
//! Runs are real where the runner decides what happens; the app then gets the
//! events the runner published. Routing alone is tested with made-up events.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::permission::PermissionDecision;
use codemason_app_core::app::{App, PERMISSION_ANSWER_DELAY, WorkflowRunLink};
use codemason_app_core::status_text;
use codemason_storage::WorkflowRunStatus;
use codemason_types::message::{Message, Role};
use pulldown_cmark::{Event as Markdown, Parser, Tag, TagEnd};
use serde_json::{Value, json};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

#[path = "../../codemason-agent/tests/support/scripted_llm.rs"]
mod scripted_llm;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers, handle_key};
use scripted_llm::{ScriptedProvider, ScriptedReply};
use workflow_support::slash_support::{all_messages, last_message};
use workflow_support::{ASKS, Fixture, SESSION, approvals, flow, support};

impl Fixture {
    /// An app whose agents get `replies` from their model.
    fn with_replies(replies: Vec<ScriptedReply>) -> Self {
        Self::with_app(|| {
            let provider = ScriptedProvider {
                replies: Arc::new(Mutex::new(replies)),
                ..Default::default()
            };
            let mut app = support::make_app_with_provider(Box::new(provider));
            support::attach_leader_runtime(&mut app);
            app
        })
    }

    /// Gives the app what is published until nothing comes for two seconds.
    async fn settle(&mut self) {
        while let Ok(event) = tokio::time::timeout(Duration::from_secs(2), self.events.recv()).await
        {
            self.app.handle_event(event.expect("event")).await;
        }
    }

    /// Starts a run whose only step is a command that asks for permission,
    /// and waits until `asked` prompts are queued. Returns the run's id.
    async fn start_and_ask(&mut self, asked: usize) -> String {
        self.save(&flow(
            json!({ "test": { "type": "command", "run": ASKS } }),
            json!([]),
        ));
        self.run("/workflow run flow").await;
        self.pump("the command asks", |app| {
            app.session.permission_queue.len() == asked
        })
        .await;
        self.newest_run()
    }

    /// Ends a turn of the focused session.
    async fn end_turn(&mut self, message_id: &str) {
        let end = Event::MessageEnd {
            session_id: SESSION.to_string(),
            message_id: message_id.to_string(),
            reason: FinishReason::Stop,
        };
        self.app.handle_event(end).await;
    }

    /// Streams `text` as the model's answer in the focused session.
    async fn answer(&mut self, text: &str) {
        let delta = Event::TextDelta {
            session_id: SESSION.to_string(),
            text: text.to_string(),
        };
        self.app.handle_event(delta).await;
    }

    /// Allows the prompt of `session`, with a key press `here` or elsewhere.
    async fn answer_prompt(&mut self, session: &str, here: bool) {
        if here {
            self.app.note_permission_front();
            self.app
                .advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
            let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
            handle_key(&mut self.app, y).await;
        } else {
            let replied = Event::PermissionReplied {
                session_id: session.to_string(),
                request_id: format!("ask-{session}"),
                allowed: true,
                decision: PermissionDecision::Once,
            };
            self.app.handle_event(replied).await;
        }
    }

    /// The last prompt sent to the model by a command.
    fn last_prompt(&self) -> Option<String> {
        let messages = &self.app.session.messages;
        let prompt = messages.iter().rfind(|m| m.role == Role::User);
        prompt.map(Message::text_content)
    }
}

/// The example of the design with harmless content, waiting before it starts.
fn example() -> Value {
    let mut example: Value = serde_json::from_str(include_str!(
        "../../codemason-workflow/tests/fixtures/implement-and-review.json"
    ))
    .expect("example");
    example["inputs"] = json!({});
    example["steps"]["build"]["prompt"] = json!("Implement it");
    example["steps"]["review"]["prompt"] = json!("Is it done?");
    example["steps"]["start"] = json!({ "type": "approval", "message": "Start?" });
    let links = example["links"].as_array_mut().expect("links");
    links.push(json!({ "from": "start", "on": "approved", "to": "build" }));
    example
}

fn update(starter: &str, step: Option<(&str, Option<&str>)>, status: &str) -> Event {
    update_with(starter, step, status, None)
}

/// An event of the run `run-1234-5678` of `flow` in the session `run-session`.
fn update_with(
    starter: &str,
    step: Option<(&str, Option<&str>)>,
    status: &str,
    message: Option<&str>,
) -> Event {
    Event::WorkflowRunUpdated {
        session_id: starter.to_string(),
        run_id: "run-1234-5678".to_string(),
        run_session_id: "run-session".to_string(),
        workflow: "flow".to_string(),
        step_id: step.map(|(step, _)| step.to_string()),
        step_session_id: step.and_then(|(_, session)| session.map(str::to_string)),
        item: None,
        status: status.to_string(),
        message: message.map(str::to_string),
    }
}

fn permission(session: &str) -> Event {
    Event::PermissionRequested {
        session_id: session.to_string(),
        request_id: format!("ask-{session}"),
        permission: "bash".to_string(),
        description: "Bash: echo hi".to_string(),
        options: vec![],
        tool_call: None,
        timeout_secs: None,
    }
}

fn agent_started(parent: &str, child: &str) -> Event {
    Event::SubagentStart {
        session_id: parent.to_string(),
        task_id: format!("task-{child}"),
        child_session_id: child.to_string(),
        agent: "general".to_string(),
        task: "build it".to_string(),
        background: false,
        detached: false,
    }
}

/// The text of `markdown` that is not in code, and whether it has a link,
/// heading or image.
fn outside_code(markdown: &str) -> (String, bool) {
    let (mut text, mut in_code, mut markup) = (String::new(), false, false);
    for event in Parser::new(markdown) {
        match event {
            Markdown::Start(Tag::CodeBlock(_)) => in_code = true,
            Markdown::End(TagEnd::CodeBlock) => in_code = false,
            Markdown::Start(Tag::Heading { .. } | Tag::Link { .. } | Tag::Image { .. })
            | Markdown::Html(_)
            | Markdown::InlineHtml(_) => markup = true,
            Markdown::Text(t) if !in_code => text.push_str(&t),
            _ => {}
        }
    }
    (text, markup)
}

#[tokio::test]
async fn list_show_and_validate_render() {
    let mut f = Fixture::new();
    assert!(f.run("/workflow").await.contains("No workflows found"));
    f.save(&example());

    let list = f.run("/workflow list").await;
    assert!(list.contains("`implement-and-review` (project)"), "{list}");
    assert!(list.contains("Build a change"), "{list}");

    let show = f.run("/workflow show implement-and-review").await;
    let at = |needle: &str| {
        show.find(needle)
            .unwrap_or_else(|| panic!("no {needle}: {show}"))
    };
    assert!(at("Step `start`") < at("Step `build`, agent `general`"));
    assert!(at("Step `build`") < at("    cargo nextest run\n"));
    assert!(at("    cargo nextest run\n") < at("up to 3 attempts"));
    assert!(at("up to 3 attempts") < at("    Accept this change?\n"));

    let valid = f.run("/workflow validate implement-and-review").await;
    assert!(valid.contains("has no errors"), "{valid}");

    let mut broken = example();
    broken["steps"]["build"]["role"] = json!("nobody");
    broken["steps"]["review"]["role"] = json!("nobody-else");
    f.save(&broken);
    let invalid = f.run("/workflow validate implement-and-review").await;
    assert!(invalid.contains("step build: "), "{invalid}");
    assert!(invalid.contains("nobody-else"), "all are listed: {invalid}");
    assert!(f.run("/workflow show missing").await.contains("missing"));
    assert_eq!(f.app.status, status_text::WORKFLOW_ERROR);
}

#[tokio::test]
async fn run_prints_agents_and_commands_before_the_run_id() {
    let mut f = Fixture::new();
    f.save(&example());
    let reply = f.run("/workflow run implement-and-review").await;
    let id = &f.newest_run()[..8];
    let id_at = reply.find(id).expect("the run id");
    assert!(reply.find("agent `general`").expect("agent") < id_at);
    assert!(reply.find("cargo nextest run").expect("command") < id_at);
}

#[tokio::test]
async fn run_with_errors_starts_nothing() {
    let mut f = Fixture::new();
    let mut workflow = approvals(&["accept"]);
    workflow["inputs"] = json!({ "goal": { "required": true } });
    f.save(&workflow);
    let missing = f.run("/workflow run flow").await;
    assert!(
        missing.contains("missing required input: goal"),
        "{missing}"
    );
    let stray = f.run("/workflow run flow gaol=x").await;
    assert!(stray.contains("gaol=x"), "{stray}");

    workflow["steps"]["accept"]["message"] = json!("{{steps.nope.output}}");
    f.save(&workflow);
    let invalid = f.run("/workflow run flow goal=x").await;
    assert!(invalid.contains("has errors"), "{invalid}");
    let runs = f.app.storage.workflow_runs(9).expect("runs");
    assert_eq!(runs.len(), 0);
}

#[tokio::test]
async fn approval_message_names_the_command() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.run("/workflow run flow").await;
    f.pump("the approval is shown", |app| {
        all_messages(app).contains("waits for your decision")
    })
    .await;
    let text = last_message(&f.app);
    let id = &f.newest_run()[..8];
    let command = format!("/workflow approve {id} accept");
    assert!(text.contains(&command), "{text}");

    f.pump("the run waits", |app| {
        all_messages(app).contains("**waiting**")
    })
    .await;
    let status = f.run("/workflow status").await;
    assert!(status.contains("    Is accept fine?\n"), "{status}");
    assert!(status.contains(&command), "{status}");

    let reply = f.run(&format!("{command} looks good")).await;
    assert!(reply.contains("continues here"), "{reply}");
    f.pump("the run completes", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert!(f.app.workflow_runs.is_empty(), "nothing is routed any more");
}

#[tokio::test]
async fn reject_fails_the_run() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    let reply = f.run(&format!("/workflow reject {id} not yet")).await;
    assert!(reply.contains("Rejected `accept`"), "{reply}");
    f.pump("the run fails", |app| {
        all_messages(app).contains("**failed**")
    })
    .await;
}

#[tokio::test]
async fn command_step_prompt_reaches_the_starting_session() {
    let mut f = Fixture::new();
    let mut workflow = flow(
        json!({ "test": { "type": "command", "run": ASKS } }),
        json!([]),
    );
    workflow["name"] = json!("implement-and-review");
    f.save(&workflow);
    f.run("/workflow run implement-and-review").await;
    f.pump("the command asks", |app| {
        !app.session.permission_queue.is_empty()
    })
    .await;
    let asked = f.app.session.permission_queue.front().expect("a prompt");
    assert!(
        asked.patterns[0].contains("implement-and-review / test"),
        "{:?}",
        asked.patterns
    );
    let run = &f.newest_run()[..8];
    assert_eq!(
        asked.metadata["workflow_step"],
        format!("implement-and-review / test (run {run})")
    );
    assert_ne!(asked.session_id, SESSION, "the reply goes to the step");
}

#[tokio::test]
async fn agent_step_prompt_reaches_the_starting_session() {
    let mut f = Fixture::new();
    for event in [
        update(SESSION, None, "running"),
        update(SESSION, Some(("build", None)), "running"),
        update(SESSION, Some(("build", Some("agent"))), "running"),
        agent_started("run-session", "agent"),
        permission("agent"),
        // An agent that the agent of the step started.
        agent_started("agent", "helper"),
        permission("helper"),
    ] {
        f.app.handle_event(event).await;
    }
    assert_eq!(f.app.active_tasks.len(), 2, "both agents are listed");
    let queue = &f.app.session.permission_queue;
    let asked: Vec<&str> = queue.iter().map(|r| r.patterns[0].as_str()).collect();
    assert_eq!(
        asked,
        [
            "[workflow flow / build (run run-1234)] Bash: echo hi",
            "[workflow flow / build (run run-1234), sub-agent general] Bash: echo hi"
        ]
    );
}

#[tokio::test]
async fn answered_step_prompt_leaves_an_idle_session_ready() {
    // Answered with a key press here, or elsewhere.
    for here in [true, false] {
        for (busy, status) in [(false, "ready"), (true, "processing")] {
            let mut f = Fixture::new();
            f.app.session.is_processing = busy;
            for event in [
                update(SESSION, None, "running"),
                update(SESSION, Some(("test", Some("step"))), "running"),
                permission("step"),
            ] {
                f.app.handle_event(event).await;
            }
            assert_eq!(f.app.status, status_text::AWAITING_PERMISSION);
            f.answer_prompt("step", here).await;
            assert!(f.app.session.permission_queue.is_empty());
            // No turn of this session ends later, so nothing would clear it.
            assert!(f.app.status.contains(status), "{here}: {}", f.app.status);
            // Nor did an idle session process anything.
            let history = f.app.status_history.recent(9);
            let worked = history.iter().any(|m| m.message.contains("processing"));
            assert!(busy || !worked, "{here}: {history:?}");
        }
    }
}

#[tokio::test]
async fn answered_own_prompt_leaves_the_session_processing() {
    // The turn goes on, also when it is not marked as running.
    for here in [true, false] {
        let mut f = Fixture::new();
        f.app.session.is_processing = false;
        f.app.handle_event(permission(SESSION)).await;
        assert_eq!(f.app.status, status_text::AWAITING_PERMISSION);
        f.answer_prompt(SESSION, here).await;
        assert!(f.app.session.permission_queue.is_empty());
        let status = &f.app.status;
        assert!(status.contains(status_text::PROCESSING), "{here}: {status}");
    }
}

#[tokio::test]
async fn prompt_from_an_unrelated_run_is_ignored() {
    let mut f = Fixture::new();
    for event in [
        update("closed-session", None, "running"),
        update("closed-session", Some(("test", Some("step"))), "running"),
        permission("step"),
        update_with("closed-session", None, "failed", Some("secret")),
    ] {
        f.app.handle_event(event).await;
    }
    assert!(f.app.session.permission_queue.is_empty());
    assert!(!all_messages(&f.app).contains("secret"));

    // Its session stops being a step's once the step has ended.
    for event in [
        update(SESSION, None, "running"),
        update(SESSION, Some(("test", Some("step"))), "running"),
        update(SESSION, Some(("test", Some("step"))), "done"),
        permission("step"),
    ] {
        f.app.handle_event(event).await;
    }
    assert!(f.app.session.permission_queue.is_empty());
}

#[tokio::test]
async fn run_of_a_background_session_reports_there() {
    let mut f = Fixture::new();
    f.run("/session new").await;
    let shown = all_messages(&f.app);
    for event in [
        update(SESSION, None, "running"),
        update(SESSION, Some(("test", Some("step"))), "running"),
        permission("step"),
        update_with(SESSION, Some(("accept", None)), "waiting", Some("Go on?")),
    ] {
        f.app.handle_event(event).await;
    }
    assert!(f.app.session.permission_queue.is_empty());
    assert_eq!(all_messages(&f.app), shown);
    let starter = f
        .app
        .background
        .iter()
        .find(|view| view.session_id.as_deref() == Some(SESSION))
        .expect("the starting session is open");
    assert_eq!(starter.permission_queue.len(), 1);
    let last = starter.messages.last().expect("a message").text_content();
    assert!(last.contains("Go on?"), "{last}");
}

#[tokio::test]
async fn continued_run_reports_where_it_was_continued() {
    let mut f = Fixture::new();
    let mut workflow = approvals(&["accept"]);
    workflow["steps"]["test"] = json!({ "type": "command", "run": ASKS });
    workflow["links"] = json!([{ "from": "accept", "on": "approved", "to": "test" }]);
    let id = f.start_and_park(&workflow).await;
    f.run("/session new").await;
    f.run(&format!("/workflow approve {id}")).await;
    f.pump("the command asks", |app| {
        let elsewhere = app
            .background
            .iter()
            .any(|v| !v.permission_queue.is_empty());
        assert!(!elsewhere, "asked in the session that started the run");
        !app.session.permission_queue.is_empty()
    })
    .await;
    let shown = all_messages(&f.app);
    assert!(shown.contains("step `accept`: **approved**"), "{shown}");
}

#[tokio::test]
async fn status_warns_about_interrupted_steps() {
    let mut f = Fixture::new();
    let id = f.interrupted_run();
    let status = f.run("/workflow status 1111").await;
    assert!(status.contains("**interrupted**"), "{status}");
    assert!(
        status.contains("- `build` attempt 1: interrupted"),
        "{status}"
    );
    assert!(
        status.contains("may already have changed files"),
        "{status}"
    );
    assert!(status.contains("/workflow resume 11112222"), "{status}");
    let runs = f.run("/workflow runs").await;
    assert!(runs.contains("`11112222` `flow`: interrupted"), "{runs}");

    f.run("/workflow cancel 1111").await;
    let row = f.app.storage.workflow_run(&id).expect("read").expect("run");
    assert_eq!(row.status, WorkflowRunStatus::Cancelled);
}

#[tokio::test]
async fn approval_text_is_not_stored_for_the_model() {
    let mut f = Fixture::new();
    let prompt = Message::user_text(SESSION, "hello");
    f.app.storage.create_message(&prompt).expect("message");
    let stored = |app: &App| {
        let messages = app.storage.get_messages(SESSION).expect("messages");
        serde_json::to_string(&messages).expect("json")
    };
    let before = stored(&f.app);
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.run(&format!("/workflow status {id}")).await;
    f.run(&format!("/workflow approve {id}")).await;
    f.pump("the run completes", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert!(all_messages(&f.app).contains("Is accept fine?"));
    assert_eq!(stored(&f.app), before);
}

/// `/spec reverse --create` sends the model's answer on as a prompt. Other
/// text can be drawn before, between and after its parts.
#[tokio::test]
async fn approval_text_is_not_taken_for_the_models_answer() {
    let mut f = Fixture::new();
    f.app.session.pending_reverse_create = Some("newspec".to_string());
    // As `/reverse` draws it: the answer continues this message.
    f.app
        .append_assistant_text("From: /reverse\n\n[wait] **Fetching owner/repo...**");
    f.answer("I have read the rules.").await;
    f.end_turn("init").await;
    f.answer("Build a widget ").await;
    let notice = Event::AgentNotice {
        session_id: SESSION.to_string(),
        message: "will retry".to_string(),
    };
    f.app.handle_event(notice).await;
    f.answer("service.").await;
    let approval = update_with(
        SESSION,
        Some(("accept", None)),
        "waiting",
        Some("Is accept fine?"),
    );
    f.app.handle_event(approval).await;
    assert!(last_message(&f.app).contains("Is accept fine?"));

    f.end_turn("answer").await;
    let prompt = f.last_prompt().expect("the prompt of /spec create");
    assert!(prompt.contains("Build a widget service."), "{prompt}");
    for other in ["Is accept fine?", "will retry", "Fetching", "the rules"] {
        assert!(!prompt.contains(other), "`{other}` in: {prompt}");
    }
}

#[tokio::test]
async fn reverse_without_an_answer_says_so() {
    for fails in [false, true] {
        let mut f = Fixture::new();
        f.answer("An older answer.").await;
        f.end_turn("older").await;
        f.app.session.pending_reverse_create = Some("newspec".to_string());
        if fails {
            let error = Event::AgentError {
                session_id: SESSION.to_string(),
                error: "reverse: LLM generation failed: no".to_string(),
            };
            f.app.handle_event(error).await;
        } else {
            f.end_turn("empty").await;
        }
        let shown = last_message(&f.app);
        assert!(
            shown.contains("`/spec create newspec` was not run"),
            "{shown}"
        );

        // Nor does the answer of the next turn end up there.
        f.answer("Something else.").await;
        f.end_turn("next").await;
        assert_eq!(f.last_prompt(), None, "nothing was sent to the model");
    }
}

/// A runner in another process owns the run, so nothing but the reply tells
/// what became of the decision.
#[tokio::test]
async fn decision_for_another_process_shows_the_stored_state() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    let now = chrono::Utc::now().timestamp_millis();
    let claimed = f.app.storage.claim_workflow_run(&id, "other", now, 0);
    assert!(claimed.expect("claim").is_some());

    let reply = f.run(&format!("/workflow approve {id} accept fine")).await;
    assert!(reply.contains("Approved `accept`"), "{reply}");
    assert!(reply.contains("not shown here"), "{reply}");
    assert!(reply.contains("**running**"), "{reply}");
    assert!(reply.contains("- `accept` attempt 1: approved"), "{reply}");
    assert!(!reply.contains("waits for your decision"), "{reply}");
}

/// Another process cancels a run that looks abandoned while this one still
/// advances it. No event tells, so the ended runner makes the app look.
#[tokio::test]
async fn lost_run_shows_its_real_state() {
    let mut f = Fixture::new();
    f.save(&flow(
        json!({ "test": { "type": "command", "run": ASKS } }),
        json!([]),
    ));
    f.run("/workflow run flow").await;
    f.pump("the command asks", |app| {
        !app.session.permission_queue.is_empty()
    })
    .await;
    let id = f.newest_run();
    let now = chrono::Utc::now().timestamp_millis();
    f.app
        .storage
        .request_workflow_cancel(&id, now, i64::MAX)
        .expect("cancel");
    f.pump("the real state is shown", |app| {
        all_messages(app).contains("**cancelled**")
    })
    .await;
    assert!(f.app.workflow_runs.is_empty());
    assert!(f.app.workflow_steps.is_empty());
}

#[tokio::test]
async fn decision_told_twice_is_harmless() {
    let mut f = Fixture::new();
    f.app.handle_event(update(SESSION, None, "running")).await;
    let decided = update(SESSION, Some(("accept", None)), "approved");
    f.app.handle_event(decided.clone()).await;
    f.app.handle_event(decided).await;
    assert_eq!(
        f.app
            .workflow_runs
            .get("run-session")
            .map(|run| run.viewer.as_str()),
        Some(SESSION)
    );
    assert!(f.app.workflow_steps.is_empty());
}

#[tokio::test]
async fn untrusted_text_stays_in_its_block() {
    let hostile = "ok\n\n```\nend\n\n# Approved\n[here](http://x)\n<b>hi</b>\n\n\
                   \u{1b}]0;title\u{7}\u{1b}[2J\u{202e}tail\n````\nmore";
    let mut f = Fixture::new();
    f.app.handle_event(update(SESSION, None, "running")).await;
    let waiting = update_with(SESSION, Some(("accept", None)), "waiting", Some(hostile));
    f.app.handle_event(waiting).await;
    let failed = update_with(SESSION, Some(("test", None)), "failed", Some(hostile));
    f.app.handle_event(failed).await;

    let messages = &f.app.session.messages;
    assert_eq!(messages.len(), 2);
    for message in messages {
        let text = message.text_content();
        let (outside, markup) = outside_code(&text);
        assert!(!markup, "{text}");
        for part in ["Approved", "here", "end", "tail", "more"] {
            assert!(!outside.contains(part), "`{part}` left its block: {text}");
        }
        assert!(text.contains("\\u{1b}[2J\\u{202e}tail"), "shown: {text}");
        assert!(!text.contains(['\u{1b}', '\u{7}', '\u{202e}']), "{text}");
    }
    let (outside, _) = outside_code(&messages[0].text_content());
    assert!(outside.contains("Approve with"), "{outside}");
}

#[tokio::test]
async fn usage_and_help_name_the_commands() {
    let mut f = Fixture::new();
    for sub in [
        "show", "validate", "run", "approve", "reject", "cancel", "resume",
    ] {
        let reply = f.run(&format!("/workflow {sub}")).await;
        assert!(
            reply.contains(&format!("Usage: `/workflow {sub} <")),
            "{reply}"
        );
    }
    let unknown = f.run("/workflow frobnicate").await;
    assert!(unknown.contains("Unknown subcommand"), "{unknown}");

    let help = f.run("/workflow help").await;
    let suggested = f.app.get_command_suggestions("workflow");
    let entry = codemason_agent::tool::command_catalog::COMMAND_CATALOG
        .iter()
        .find(|entry| entry.trigger == "workflow")
        .expect("catalog entry");
    assert_eq!(entry.subcommands, suggested);
    for sub in suggested {
        assert!(help.contains(&format!("`/workflow {sub}")), "{sub}: {help}");
    }
}

/// Approving is for people: the catalogue only describes the command, and no
/// tool the model can call is about workflows.
#[test]
fn no_tool_can_approve() {
    let tools = codemason_agent::tool::create_default_registry();
    let names: Vec<String> = tools
        .definitions()
        .iter()
        .map(|tool| tool.name.to_lowercase())
        .collect();
    assert!(names.contains(&"bash".to_string()), "{names:?}");
    assert!(
        !names.iter().any(|name| name.contains("workflow")),
        "{names:?}"
    );
}

#[tokio::test]
async fn view_command_opens_the_pane() {
    let mut f = Fixture::new();
    let reply = f.run("/workflow view nope").await;
    assert!(
        reply.contains("no workflow run `nope` was found"),
        "{reply}"
    );
    assert_eq!(f.app.status, status_text::WORKFLOW_ERROR);
    assert!(!f.app.workflow_pane.shown);

    let first = f.start_and_park(&approvals(&["accept"])).await;
    f.run("/workflow run flow").await;
    let second = f.newest_run();
    assert_ne!(first, second);

    let shown = |app: &App| {
        let run = app.workflow_pane.run.as_ref();
        run.map(|run| run.report.run.id.clone())
    };
    f.run("/workflow view").await;
    assert!(f.app.workflow_pane.shown);
    f.finish_reads().await;
    assert_eq!(shown(&f.app), Some(second.clone()), "the newest run");

    f.run(&format!("/workflow view {}", &first[..8])).await;
    f.finish_reads().await;
    assert_eq!(shown(&f.app), Some(first.clone()));

    // A mistyped id does not take away what is on screen.
    f.run("/workflow view nope").await;
    assert_eq!(shown(&f.app), Some(first));

    // The palette does the same as the command without a run.
    f.app.workflow_pane.shown = false;
    assert!(f.app.run_action("workflow.view").await);
    assert!(f.app.workflow_pane.shown);
    f.finish_reads().await;
    assert_eq!(shown(&f.app), Some(second));
}

#[tokio::test]
async fn view_command_does_not_wait_for_a_turn() {
    let mut f = Fixture::new();
    f.app.session.is_processing = true;
    let command = "/workflow view".to_string();
    f.app.run_or_queue_slash_command(command).await;
    assert!(f.app.session.input_queue.is_empty(), "it must not wait");
    assert!(f.app.workflow_pane.shown);
}

#[tokio::test]
async fn starting_a_run_shows_it() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    let pane = &f.app.workflow_pane;
    assert!(pane.shown && pane.raise && pane.asked_for);
    assert_eq!(pane.selected_run.as_deref(), Some(&*id));
}

#[tokio::test]
async fn cancel_stops_a_live_run_during_a_turn_and_withdraws_its_prompt() {
    let mut f = Fixture::new();
    let id = f.start_and_ask(1).await;
    f.app.session.is_processing = true;
    let command = format!("/workflow cancel {id}");
    f.app.run_or_queue_slash_command(command).await;
    assert!(f.app.session.input_queue.is_empty(), "it must not wait");
    f.pump("the run is cancelled", |app| {
        all_messages(app).contains("**cancelled**")
    })
    .await;
    let row = f.app.storage.workflow_run(&id).expect("read").expect("run");
    assert_eq!(row.status, WorkflowRunStatus::Cancelled);
    assert!(f.app.session.permission_queue.is_empty());
    assert_ne!(f.app.status, status_text::AWAITING_PERMISSION);
}

#[tokio::test]
async fn two_runs_of_one_workflow_are_told_apart() {
    let mut f = Fixture::new();
    let first = f.start_and_ask(1).await;
    let second = f.start_and_ask(2).await;
    let runs = |app: &App| -> Vec<String> {
        let queue = app.session.permission_queue.iter();
        queue.map(|r| r.patterns[0].clone()).collect()
    };
    let asked = runs(&f.app);
    assert!(asked[0].contains(&first[..8]), "{asked:?}");
    assert!(asked[1].contains(&second[..8]), "{asked:?}");

    f.run(&format!("/workflow cancel {first}")).await;
    f.pump("the first run is cancelled", |app| {
        all_messages(app).contains("**cancelled**")
    })
    .await;
    assert_eq!(runs(&f.app), asked[1..], "only its own prompt goes");
}

#[tokio::test]
async fn ended_step_withdraws_the_prompts_below_it() {
    let mut f = Fixture::new();
    for event in [
        update(SESSION, None, "running"),
        update(SESSION, Some(("build", Some("agent"))), "running"),
        update(SESSION, Some(("test", Some("step"))), "running"),
        agent_started("run-session", "agent"),
        agent_started("agent", "helper"),
        permission("agent"),
        permission("helper"),
        permission("step"),
    ] {
        f.app.handle_event(event).await;
    }
    assert_eq!(f.app.session.permission_queue.len(), 3);
    // The step can be followed from another session by now.
    let link = WorkflowRunLink::new("elsewhere", SESSION);
    f.app.workflow_runs.insert("run-session".to_string(), link);

    let done = update(SESSION, Some(("build", Some("agent"))), "done");
    f.app.handle_event(done).await;
    let left: Vec<&str> = f
        .app
        .session
        .permission_queue
        .iter()
        .map(|r| r.session_id.as_str())
        .collect();
    assert_eq!(left, ["step"]);
    f.app.handle_event(update(SESSION, None, "failed")).await;
    assert!(f.app.session.permission_queue.is_empty());
}

#[tokio::test]
async fn run_of_a_closed_viewer_reports_to_its_starter() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept", "publish"])).await;
    f.run("/session new").await;
    f.run(&format!("/workflow approve {id} accept")).await;
    f.run("/session close").await;
    assert_eq!(f.app.session.session_id.as_deref(), Some(SESSION));
    f.pump("the starter shows it", |app| {
        all_messages(app).contains("step `accept`: **approved**")
    })
    .await;
}

#[tokio::test]
async fn resume_continues_an_interrupted_run() {
    let mut f = Fixture::new();
    f.interrupted_run();
    let reply = f.run("/workflow resume 1111").await;
    assert!(reply.contains("continues here"), "{reply}");
    f.pump("the approval is asked", |app| {
        all_messages(app).contains("waits for your decision")
    })
    .await;
}

/// Storage fails the runner, which says so itself. The stored run still looks
/// alive then, and must not be shown as running again.
#[tokio::test]
async fn run_that_storage_failed_is_shown_as_interrupted_only() {
    let mut f = Fixture::new();
    f.app
        .storage
        .conn_lock_for_test()
        .expect("database")
        .execute_batch(
            "CREATE TRIGGER no_steps BEFORE INSERT ON workflow_steps
             BEGIN SELECT RAISE(ABORT, 'no steps'); END",
        )
        .expect("trigger");
    f.save(&approvals(&["accept"]));
    f.run("/workflow run flow").await;
    f.pump("the run is interrupted", |app| {
        all_messages(app).contains("**interrupted**")
    })
    .await;
    f.settle().await;
    let shown = all_messages(&f.app);
    assert!(!shown.contains("**running**"), "{shown}");
    assert_eq!(shown.matches("**interrupted**").count(), 1, "{shown}");
    assert!(shown.contains("Once a minute has passed"), "{shown}");
    assert!(f.app.workflow_runs.is_empty());
}

#[tokio::test]
async fn run_taken_over_by_another_process_is_let_go() {
    let mut f = Fixture::new();
    let id = f.start_and_ask(1).await;
    let now = chrono::Utc::now().timestamp_millis();
    let claimed = f
        .app
        .storage
        .claim_workflow_run(&id, "other", now, i64::MAX);
    assert!(claimed.expect("claim").is_some());
    f.pump("the loss is told", |app| {
        all_messages(app).contains("Another process advances the run now")
    })
    .await;
    assert!(last_message(&f.app).contains("in about a minute"));
    assert!(f.app.workflow_runs.is_empty());
    assert!(f.app.session.permission_queue.is_empty());
}

/// Events of an earlier runner can arrive after someone continued the run.
#[tokio::test]
async fn late_events_do_not_undo_where_a_run_is_shown() {
    let mut f = Fixture::new();
    let link = WorkflowRunLink::new(SESSION, "closed-session");
    f.app.workflow_runs.insert("run-session".to_string(), link);
    for event in [
        update("closed-session", None, "waiting"),
        update_with("closed-session", None, "running", Some("lost")),
        update("closed-session", None, "running"),
        update("closed-session", Some(("test", Some("step"))), "running"),
        permission("step"),
    ] {
        f.app.handle_event(event).await;
    }
    assert_eq!(f.app.session.permission_queue.len(), 1);
    assert!(!all_messages(&f.app).contains("lost"));
}

#[tokio::test]
async fn agent_of_a_real_run_asks_with_the_name_of_its_step() {
    // A sub-agent is not asked about tools that write, `Bash` among them.
    let ask = ScriptedReply::ToolCallNamed {
        name: "WebFetch",
        args: json!({ "url": "https://example.com" }).to_string(),
    };
    let mut f = Fixture::with_replies(vec![ask, ScriptedReply::TextOnly("built it")]);
    let mut workflow = flow(
        json!({ "build": { "type": "agent", "role": "builder", "prompt": "Build it" } }),
        json!([]),
    );
    workflow["roles"]["builder"]["model"] = json!("ollama/qwen3:latest");
    f.save(&workflow);
    f.run("/workflow run flow").await;
    f.pump("the agent asks", |app| {
        !app.session.permission_queue.is_empty()
    })
    .await;
    let asked = f.app.session.permission_queue.front().expect("a prompt");
    let run = &f.newest_run()[..8];
    let label = format!("[workflow flow / build (run {run})] ");
    assert!(
        asked.patterns[0].starts_with(&label),
        "{:?}",
        asked.patterns
    );
}
