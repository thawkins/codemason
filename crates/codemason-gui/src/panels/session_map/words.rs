//! What the cards of the session map say: the words, icon and colour family for
//! each state, and the facts about a `/loop` or a `/spec impl` run.
//!
//! Dependencies: `codemason_app_core::session_map` for the snapshot. Nothing
//! here draws or reads anything.

use std::time::{Duration, Instant};

use codemason_app_core::agent_rows::{RowTip, TipField, TipTone};
use codemason_app_core::app::SpecOutcome;
use codemason_app_core::context_panel::format_tokens;
use codemason_app_core::message_blocks::{SpecTaskRow, SpecTaskState};
use codemason_app_core::session_map::{
    MapAgent, MapApproval, MapLoop, MapRequest, MapSession, MapSpec, Outcome, RequestStatus,
    SpecRunState, Work, needs_answer,
};
use codemason_types::WaitKind;

use crate::icons::Icon;
use crate::material::map_card::MapTone;
use crate::material::run_card::Part;

/// A state as a card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// It in words.
    pub words: String,
    /// Its icon.
    pub icon: Icon,
    /// Its colour family.
    pub tone: MapTone,
}

impl State {
    /// The state `words`.
    fn new(words: impl Into<String>, icon: Icon, tone: MapTone) -> Self {
        Self {
            words: words.into(),
            icon,
            tone,
        }
    }
}

/// How long ago something was, in one unit.
///
/// # Arguments
///
/// * `age` - the time since.
///
/// # Returns
///
/// `None` below a minute, else such as `4 min`, `2 h` or `3 d`.
#[must_use]
pub fn age(age: Duration) -> Option<String> {
    let minutes = age.as_secs() / 60;
    match minutes {
        0 => None,
        1..60 => Some(format!("{minutes} min")),
        60..1440 => Some(format!("{} h", minutes / 60)),
        _ => Some(format!("{} d", minutes / 1440)),
    }
}

/// The state of a session's card.
///
/// # Arguments
///
/// * `session` - the session.
/// * `now` - the time of the frame, for how long it has worked or waited.
#[must_use]
pub fn session_state(session: &MapSession, now: Instant) -> State {
    let mut state = match session.work {
        Work::Working => {
            let runs_loop = session.loop_run.as_ref().is_some_and(MapLoop::is_running);
            let spec = session.spec_run.as_ref().map(|spec| &spec.state);
            let words = if runs_loop {
                "working in a loop"
            } else if spec == Some(&SpecRunState::Running) {
                "working on a spec"
            } else {
                "working"
            };
            State::new(words, Icon::Autofix, MapTone::Working)
        }
        Work::NeedsApproval => needs_you(&waits(&session.approvals)),
        Work::NeedsPermission
        | Work::NeedsAnswer
        | Work::NeedsPlan
        | Work::LoopEnded
        | Work::LoopPaused
        | Work::SpecEnded => needs_you(need(session).unwrap_or_default()),
        Work::WaitsForAutofix => {
            let words = match session.requests.first() {
                Some((_, _, number)) => format!("waits for Auto-fix on #{number}"),
                None => "waits for Auto-fix".to_string(),
            };
            State::new(words, Icon::Eye, MapTone::Watching)
        }
        Work::Unread => State::new("finished, unread", Icon::Check, MapTone::Done),
        Work::Failed => State::new("failed", Icon::Cross, MapTone::Bad),
        Work::Idle => State::new("idle", Icon::Pause, MapTone::Resting),
        Work::Paused => State::new("paused", Icon::Pause, MapTone::Resting),
        Work::Blocked => State::new("waits", Icon::Pause, MapTone::Resting),
        Work::Done => State::new("done", Icon::Check, MapTone::Done),
    };
    let is_timed = matches!(state.tone, MapTone::Working | MapTone::Waiting);
    let mut since = session.since.filter(|_| is_timed);
    if let Some(longest) = session.approvals.first()
        && session.work != Work::NeedsApproval
    {
        // The session does something else, and a workflow run of it waits as well.
        let what = waits(&session.approvals);
        let is_waiting = state.tone == MapTone::Waiting;
        state = if is_waiting {
            State {
                words: format!("{}, {what}", state.words),
                ..state
            }
        } else {
            let words = format!("{}, needs you: {what}", state.words);
            State::new(words, Icon::Warning, MapTone::Waiting)
        };
        // How long the person is waited for, not how long it has worked.
        let own = since.filter(|_| is_waiting);
        since = Some(own.map_or(longest.since, |own| own.min(longest.since)));
    }
    if session.turn_failed && state.tone == MapTone::Waiting {
        state.words = format!("failed, {}", state.words);
    }
    if let Some(age) = since.and_then(|since| age(now.saturating_duration_since(since))) {
        state.words = format!("{}, {age}", state.words);
    }
    state
}

/// The state of a session that waits for the person, for a card where the words of
/// [`session_state`] have no room, as when it waits for two things. It leaves out for how
/// long, and what the card of a run says already.
///
/// # Arguments
///
/// * `session` - the session.
///
/// # Returns
///
/// `None` for a session whose words are short whatever it does.
#[must_use]
pub fn short_state(session: &MapSession) -> Option<String> {
    if session.approvals.is_empty() && !session.turn_failed {
        return None;
    }
    let approvals = (!session.approvals.is_empty()).then(|| waits(&session.approvals));
    let own = need(session).map(ToString::to_string);
    let needs: Vec<String> = own.into_iter().chain(approvals).collect();
    let does = match session.work {
        _ if needs.is_empty() => return None,
        _ if session.turn_failed => "failed, ",
        Work::Working => "working, ",
        Work::Paused => "paused, ",
        Work::NeedsPermission
        | Work::NeedsAnswer
        | Work::NeedsPlan
        | Work::NeedsApproval
        | Work::LoopEnded
        | Work::LoopPaused
        | Work::SpecEnded
        | Work::WaitsForAutofix
        | Work::Unread
        | Work::Failed
        | Work::Idle
        | Work::Blocked
        | Work::Done => "",
    };
    Some(format!("{does}needs: {}", needs.join(", ")))
}

/// What `session` itself needs from the person, but for the approvals of its workflow
/// runs.
fn need(session: &MapSession) -> Option<&'static str> {
    match session.work {
        Work::NeedsPermission => Some("permission"),
        Work::NeedsAnswer => Some("question"),
        Work::NeedsPlan => Some("plan"),
        Work::LoopEnded => Some("loop finished"),
        Work::LoopPaused => Some("loop paused"),
        Work::SpecEnded => {
            let spec = session.spec_run.as_ref();
            Some(if spec.is_some_and(|spec| stop_reason(spec).is_some()) {
                "spec stopped"
            } else {
                "spec finished"
            })
        }
        Work::Working
        | Work::NeedsApproval
        | Work::WaitsForAutofix
        | Work::Unread
        | Work::Failed
        | Work::Idle
        | Work::Paused
        | Work::Blocked
        | Work::Done => None,
    }
}

/// What the workflow runs `waiting` of a session wait for.
fn waits(waiting: &[MapApproval]) -> String {
    let kinds = [
        (WaitKind::Approval, "approval", "approvals"),
        (WaitKind::Answer, "answer", "answers"),
    ];
    let parts = kinds.into_iter().filter_map(|(kind, one, several)| {
        match waiting.iter().filter(|it| it.kind == kind).count() {
            0 => None,
            1 => Some(one.to_string()),
            count => Some(format!("{count} {several}")),
        }
    });
    parts.collect::<Vec<_>>().join(", ")
}

/// The state of a session that waits for the person because of `what`.
fn needs_you(what: &str) -> State {
    let words = format!("needs you: {what}");
    State::new(words, Icon::Warning, MapTone::Waiting)
}

/// The state of an agent's card.
///
/// # Arguments
///
/// * `agent` - the agent.
#[must_use]
pub fn agent_state(agent: &MapAgent) -> State {
    let waiting = |words: &str| State::new(words, Icon::Warning, MapTone::Waiting);
    let resting = |words: &str| State::new(words, Icon::Pause, MapTone::Resting);
    match agent.work {
        Work::Working => State::new("running", Icon::Autofix, MapTone::Working),
        Work::NeedsPermission => waiting("asks for permission"),
        Work::NeedsAnswer => waiting("asks a question"),
        Work::NeedsPlan => waiting("has a plan to approve"),
        Work::NeedsApproval => waiting("waits for an approval"),
        Work::WaitsForAutofix => State::new("waits for Auto-fix", Icon::Eye, MapTone::Watching),
        Work::Failed => State::new("failed", Icon::Cross, MapTone::Bad),
        Work::Idle => resting("idle"),
        Work::Paused => resting("paused"),
        Work::Blocked if agent.waits_for.is_empty() => resting("waits"),
        Work::Blocked => resting(&format!("waits for {}", agent.waits_for.join(", "))),
        Work::Unread | Work::Done | Work::SpecEnded | Work::LoopEnded | Work::LoopPaused => {
            State::new("done", Icon::Check, MapTone::Done)
        }
    }
}

/// The tooltip of an agent's card: what it was told to do.
///
/// # Arguments
///
/// * `agent` - the agent.
///
/// # Returns
///
/// `None` for an agent that is not active.
#[must_use]
pub fn agent_tip(agent: &MapAgent) -> Option<RowTip> {
    let prompt = agent.prompt.as_ref()?;
    let tone = if needs_answer(agent.work) {
        TipTone::Waiting
    } else {
        TipTone::Active
    };
    Some(RowTip {
        heading: agent.name.clone(),
        state: agent_state(agent).words,
        tone,
        fields: Vec::new(),
        // Below the rest, over the whole width.
        hint: Some(format!("Prompt: {prompt}")),
    })
}

/// The state of a request's card.
///
/// # Arguments
///
/// * `request` - the request.
#[must_use]
pub fn request_state(request: &MapRequest) -> State {
    match request.status {
        RequestStatus::AutofixPaused => {
            State::new("Auto-fix paused", Icon::Warning, MapTone::Waiting)
        }
        RequestStatus::Conflict => State::new("conflict with its base", Icon::Cross, MapTone::Bad),
        RequestStatus::ChecksFailed => State::new("checks failed", Icon::Cross, MapTone::Bad),
        RequestStatus::ChecksRunning => {
            State::new("checks running", Icon::Autofix, MapTone::Working)
        }
        RequestStatus::Ready => State::new("ready to merge", Icon::Check, MapTone::Good),
        RequestStatus::Open => State::new("open", Icon::Merge, MapTone::Resting),
        RequestStatus::Unavailable => State::new("state unavailable", Icon::Info, MapTone::Resting),
    }
}

/// What an event did to its session, for its label and its line.
///
/// # Arguments
///
/// * `outcome` - what it did.
///
/// # Returns
///
/// `None` for an event that only informs.
#[must_use]
pub const fn outcome(outcome: Outcome) -> Option<&'static str> {
    match outcome {
        Outcome::Woken => Some("session woken"),
        Outcome::Queued => Some("queued"),
        Outcome::NotDelivered => Some("not delivered"),
        Outcome::Notice => None,
    }
}

/// What the card of a run says.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// What runs, or how it ended.
    pub title: String,
    /// What it works on, or what comes next.
    pub detail: Vec<Part>,
    /// How far it has come, 0 to 1, if it has an end.
    pub progress: Option<f32>,
    /// Its numbers and limits.
    pub facts: String,
    /// The colour family of its state.
    pub tone: MapTone,
    /// Whether it waits to be acknowledged.
    pub has_ended: bool,
    /// All there is to say, for the tooltip.
    pub tip: RowTip,
}

/// The tone of a run that has not ended in a session that does `work`: while
/// that waits for the person or was interrupted, the run does not go on.
fn live_tone(work: Work) -> MapTone {
    if work == Work::Working {
        MapTone::Working
    } else {
        MapTone::Resting
    }
}

/// The tooltip of a run.
fn tip(heading: String, state: &str, tone: MapTone, fields: Vec<TipField>) -> RowTip {
    RowTip {
        heading,
        state: state.to_string(),
        tone: match tone {
            MapTone::Working => TipTone::Active,
            MapTone::Waiting => TipTone::Waiting,
            MapTone::Bad => TipTone::Alert,
            MapTone::Watching | MapTone::Good | MapTone::Resting | MapTone::Done => {
                TipTone::Resting
            }
        },
        fields,
        hint: None,
    }
}

/// `count` of `one`, in the plural where it has to be.
fn counted(count: usize, one: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {one}{s}")
}

/// `tokens` as the app writes them, without a zero behind the point.
fn short_tokens(tokens: u64) -> String {
    format_tokens(tokens).replace(".0", "")
}

/// What the card of a session's `/loop` says.
///
/// # Arguments
///
/// * `run` - the loop.
/// * `work` - what its session does.
#[must_use]
pub fn loop_words(run: &MapLoop, work: Work) -> Run {
    let spec = &run.spec;
    let steps = match (&run.end, spec.max_steps) {
        (None, Some(max)) => format!("step {} of {max}", run.steps),
        (None, None) => format!("step {}", run.steps),
        (Some(_), Some(max)) => format!("{} of {max} steps", run.steps),
        (Some(_), None) => counted(run.steps as usize, "step"),
    };
    let tokens = run.tokens.map(|tokens| match spec.cost_limit {
        Some(limit) => format!("{} of {} tokens", short_tokens(tokens), short_tokens(limit)),
        None => format!("{} tokens", short_tokens(tokens)),
    });
    let judge = if spec.judge == Some(true) {
        "a check finds the goal met"
    } else {
        "the agent says so"
    };
    let criteria = match &spec.verify_cmd {
        Some(command) => vec![
            Part::Text("Done when ".to_string()),
            Part::Code(command.clone()),
            Part::Text(" passes".to_string()),
        ],
        None => vec![Part::Text(format!("Done when {judge}"))],
    };
    let mut fields = vec![
        field("Agent", spec.agent.clone()),
        field(
            "Done when",
            match &spec.verify_cmd {
                Some(command) => format!("{command} passes"),
                None => judge.to_string(),
            },
        ),
        field("Steps", steps.clone()),
    ];
    fields.extend(tokens.clone().map(|tokens| field("Tokens", tokens)));
    for (label, values) in [
        ("May change", &spec.scope),
        ("Must not change", &spec.read_only),
        ("Tools", &spec.tool_set),
    ] {
        if !values.is_empty() {
            fields.push(field(label, values.join(", ")));
        }
    }
    let checkpoints = if spec.checkpoints { "on" } else { "off" };
    fields.push(field("Checkpoints", checkpoints.to_string()));
    fields.extend(run.last_check.clone().map(|said| field("Last check", said)));
    let goal = if spec.goal.is_empty() {
        "Loop".to_string()
    } else {
        spec.goal.clone()
    };

    if let Some(reason) = &run.paused {
        let mut facts = vec![steps];
        facts.extend(tokens);
        fields.push(field("Paused", reason.clone()));
        return Run {
            title: format!("Loop paused: {goal}"),
            detail: vec![Part::Text(reason.clone())],
            progress: run.progress(),
            facts: facts.join(" - "),
            tone: MapTone::Waiting,
            has_ended: false,
            tip: tip(goal, "paused", MapTone::Waiting, fields),
        };
    }
    let Some(end) = &run.end else {
        let mut facts = vec![steps];
        facts.extend(tokens);
        if !spec.scope.is_empty() {
            facts.push(format!("may change {}", spec.scope.join(", ")));
        }
        if !spec.read_only.is_empty() {
            facts.push(format!("must not change {}", spec.read_only.join(", ")));
        }
        if !spec.tool_set.is_empty() {
            facts.push(counted(spec.tool_set.len(), "tool"));
        }
        let tone = live_tone(work);
        let state = if tone == MapTone::Working {
            "running"
        } else {
            "waits for its session"
        };
        return Run {
            title: format!("Loop: {}", spec.goal),
            detail: criteria,
            progress: run.progress(),
            facts: facts.join(" - "),
            tone,
            has_ended: false,
            tip: tip(goal, state, tone, fields),
        };
    };
    let is_reached = end.status == "completed";
    let title = match end.status.as_str() {
        "completed" => "Loop finished: goal reached",
        "budget_exhausted" => "Loop finished: budget used up",
        "interrupted" => "Loop stopped",
        // The processor knows no other status than `error`.
        _ => "Loop failed",
    };
    let mut facts = vec![steps];
    if let Some(result) = &end.verification {
        // The processor calls it so; `check` leaves more room for the rest.
        facts.push(result.replacen("verification command", "check", 1));
        fields.push(field("Check", result.clone()));
    }
    if let Some(reason) = &end.reason {
        facts.push(reason.clone());
        fields.push(field("Reason", reason.clone()));
    }
    Run {
        title: title.to_string(),
        detail: vec![Part::Text(spec.goal.clone())],
        progress: if is_reached {
            Some(1.0)
        } else {
            run.progress()
        },
        facts: facts.join(" - "),
        tone: MapTone::Waiting,
        has_ended: true,
        tip: tip(goal, title, MapTone::Waiting, fields),
    }
}

/// One fact of a tooltip.
fn field(label: &'static str, value: String) -> TipField {
    TipField { label, value }
}

/// Why `spec` ended before its last task, if it did.
fn stop_reason(spec: &MapSpec) -> Option<&str> {
    match &spec.state {
        SpecRunState::Stopped(reason) | SpecRunState::Finished(SpecOutcome::Stopped(reason)) => {
            Some(reason)
        }
        SpecRunState::Running
        | SpecRunState::Paused
        | SpecRunState::Finished(SpecOutcome::Implemented | SpecOutcome::LeftAs(_)) => None,
    }
}

/// The ids of `tasks` in a few words: the first two, and how many more.
fn ids(tasks: &[&SpecTaskRow]) -> String {
    match tasks {
        [] => String::new(),
        [one] => one.id.clone(),
        [one, two] => format!("{}, {}", one.id, two.id),
        [one, two, more @ ..] => format!("{}, {} and {} more", one.id, two.id, more.len()),
    }
}

/// What the card of a session's `/spec impl` run says.
///
/// # Arguments
///
/// * `run` - the run.
/// * `work` - what its session does.
#[must_use]
pub fn spec_words(run: &MapSpec, work: Work) -> Run {
    let in_state = |state| run.tasks.iter().filter(move |task| task.state == state);
    let current: Vec<&SpecTaskRow> = in_state(SpecTaskState::Current).collect();
    let done = in_state(SpecTaskState::Done).count();
    let total = run.tasks.len();
    let name = &run.spec_id;
    let mut fields = Vec::new();

    let text = |text: String| vec![Part::Text(text)];
    let stopped = stop_reason(run);
    let (title, state, detail, tone) = if let Some(reason) = stopped {
        fields.push(field("Reason", reason.to_string()));
        // A run can also stop after its last task: then no task stopped it.
        let detail = if current.is_empty() {
            reason.to_string()
        } else {
            format!("stopped at {}: {reason}", ids(&current))
        };
        let title = format!("Spec stopped: {name}");
        (title, "stopped", text(detail), MapTone::Waiting)
    } else {
        match &run.state {
            SpecRunState::Finished(outcome) => {
                let detail = match outcome {
                    SpecOutcome::Implemented => vec![
                        Part::Text("Next: ".to_string()),
                        Part::Code("/spec converge".to_string()),
                        Part::Text(" checks the code".to_string()),
                    ],
                    SpecOutcome::LeftAs(note) | SpecOutcome::Stopped(note) => text(note.clone()),
                };
                let title = format!("Spec finished: {name}");
                (title, "finished", detail, MapTone::Waiting)
            }
            SpecRunState::Paused => {
                let detail = text(format!("paused at {}", ids(&current)));
                (format!("Spec: {name}"), "paused", detail, MapTone::Waiting)
            }
            SpecRunState::Running | SpecRunState::Stopped(_) => {
                let detail = match current.as_slice() {
                    [task] => vec![
                        Part::Code(task.id.clone()),
                        Part::Text(format!(" {}", task.title)),
                    ],
                    tasks => text(ids(tasks)),
                };
                (format!("Spec: {name}"), "running", detail, live_tone(work))
            }
        }
    };
    let has_ended = super::layout::has_ended(&run.state);
    let mut facts = format!("{done} of {total} tasks done");
    if !has_ended && let Some(next) = in_state(SpecTaskState::Pending).next() {
        facts = format!("{facts} - next: {} {}", next.id, next.title);
    }
    fields.push(field("Tasks", format!("{done} of {total} done")));
    Run {
        detail,
        progress: (total > 0).then_some(done as f32 / total as f32),
        facts,
        tone,
        has_ended,
        tip: tip(format!("Spec {name}"), state, tone, fields),
        title,
    }
}
