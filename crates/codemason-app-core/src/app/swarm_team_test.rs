//! The `/swarm test` and `/team test` live exercises.
//!
//! Both slash commands inject one fixed prompt into the running agent, and
//! that prompt drives a real swarm or team through its whole lifecycle: create
//! the team, seed the tasks, spawn teammates, claim and complete work, send
//! mail, and tear the team down. The exercise exists because the team and swarm
//! runtimes are the hardest part of codemason to reason about from the outside:
//! a broken binding, a wedged teammate or a mailbox that never drains shows up
//! as "the team did nothing" with no single command that proves otherwise.
//!
//! The prompt is the deliverable, not the injection: the agent does the work
//! with its own tools, so a passing `/team test` exercises exactly the code path
//! a real `/team create` would. The two prompts are separate values because the
//! two frontends differ - `/swarm test` must observe LLM decomposition, and
//! `/team test` must observe blueprint seeding - but they share one injection
//! helper so the refusals cannot drift apart.
//!
//! # Why the helper refuses
//!
//! Injecting a prompt starts an agent turn, and a turn dispatched over a live
//! one is exactly the overlap the input path refuses (FR-016). The helper
//! therefore re-checks the same gates a typed message passes and reports why it
//! refused, rather than queueing silently where the user cannot see it.
//!
//! # Non-goals
//!
//! The exercises never modify the repository under test. Every artefact they
//! produce belongs to the ephemeral team, which the exercise removes with
//! `team_cleanup` before it reports.

use super::state::{App, LogLevel};

/// The prompt `/team test` injects.
///
/// The prompt lands in the primary session, and only a team-leader agent may
/// call `team_create`, so the primary's sole job is to start a `team-leader`
/// with the exercise as its task, wait for it and relay its report. The
/// exercise names each `team_*` tool in the order that surfaces a broken
/// runtime, so a failure is attributable to one step instead of a vague "team
/// did not work". The final report is a pass/fail line per step, because that
/// is what makes the command useful as a smoke test.
pub(super) const TEAM_TEST_PROMPT: &str = "\
Run a live self-test of codemason's team runtime. This is a smoke test of \
codemason's own team subsystem, not a task on the user's project: do not modify \
any file in the repository.

Only a team-leader agent may call `team_create`, so do not call any `team_*` \
tool yourself. Instead:

1. Call `new_agent` with `agent=\"team-leader\"`, `background=true` and, as its \
`task`, the full text of the LEADER TASK below, verbatim.
2. Call `wait_agents` until that leader finishes.
3. Relay the leader's report to the user unchanged. If the leader could not be \
started or ended without a report, say so and quote the tool result.

LEADER TASK:

You are running a live self-test of codemason's team runtime. Do not modify any \
file in the repository; every artefact you create belongs to the team the test \
creates.

Work through these steps in order and record, for each one, whether it succeeded \
and the evidence (the tool result or the value you observed). Do not skip a \
failed step's dependants silently: when a step fails, mark the ones that depend \
on it as BLOCKED and say which step blocked them.

1. Create the team with `team_create` (blueprint `code-review`, no explicit \
name, so a team left over from an earlier run cannot collide), passing as \
context that this is a runtime self-test. Note the team name it returns and use \
it below.
2. Confirm the team exists by calling `team_status` and quoting its member count \
and settings (`max_teammates`, `auto_claim_tasks`, `require_plan_approval`).
3. Create two tasks with `team_task_create`: `probe-a` (title `Probe A`) and \
`probe-b` (title `Probe B`, `depends_on` `[\"probe-a\"]`). Confirm the dependency \
is recorded by listing the tasks with `team_task_list`.
4. Confirm a dangling dependency is refused: call `team_task_create` for \
`probe-dangling` with `depends_on` naming a task id that does not exist, and \
check that the call is refused and that `probe-dangling` was not created.
5. Spawn one teammate with `team_spawn` (agent type `general`), and confirm it \
appears in `team_status`.
6. Send it a mailbox message with `team_message`, then confirm delivery from the \
message count `team_status` reports.
7. Assign `probe-a` to that teammate with `team_assign_task`, then confirm the \
task moves to in progress in `team_task_list`.
8. Wait for the teammate to finish with `team_wait`. Confirm `probe-a` reaches \
`completed` with a `result` recorded, and that `probe-b` became claimable once \
its dependency completed.
9. Delete `probe-b` and `probe-dangling` if they exist, then tear everything \
down with `team_cleanup` and confirm from its result that the team was removed.

Report a Markdown table with one row per step: step number, what it exercised, \
PASS / FAIL / BLOCKED, and the evidence. Finish with one line - either \
`team self-test: PASS (9/9 steps)` or `team self-test: FAIL (n/9 steps)` - and, \
for every failure, the exact tool result text and the file and line in \
`crates/codemason-agent/src/team/` you believe is responsible. Do not claim a \
step passed unless its tool result shows it did.";

/// The prompt `/swarm test` injects.
///
/// A swarm frontend is driven by the decomposition step, so the exercise starts
/// with something that decomposes into genuinely independent subtasks and then
/// checks the parts a single-agent run never reaches: dependency ordering,
/// predecessor results reaching a dependent task, and the leader's synthesis.
pub(super) const SWARM_TEST_PROMPT: &str = "\
Run a live self-test of the swarm runtime, then report. This is a smoke test of \
codemason's own swarm subsystem, not a task on the user's project: do not modify \
any file in the repository.

Start a swarm with `/swarm` and the goal below. Use that command rather than \
calling the team tools directly, because the decomposition step is what this \
test exists to exercise:

`/swarm Count, in this repository, the number of Rust files and the number of \
`#[test]` functions, and report both totals per crate. Then write a short \
summary of which crate has the most tests and which has the fewest.`

The goal decomposes into at least two subtasks, one of which depends on the \
others, so the run exercises dependency ordering rather than only parallelism. \
If the decomposition produces a single task or no dependency edges, say so - \
that is itself a finding about the decomposition prompt.

While the swarm runs, observe and record:

1. That decomposition returned a task list at all, and quote it (id, title, \
`depends_on`, agent type) as the swarm reported it.
2. That a team was created for the swarm, and its name, from \
`/swarm status` or `team_status`.
3. That each subtask got its own teammate, and the teammate name each subtask \
was assigned to, from `team_task_list`.
4. That a dependent subtask did not start before its predecessor completed, and \
that its prompt carried a `Results from dependencies` section with the \
predecessor's recorded result.
5. That the run finished with a synthesised answer combining the subtask \
results, naming files and counts the subtasks actually reported.
6. That the swarm team was cleaned up afterwards: no team directory remains.

Report a Markdown table with one row per observation: number, what it exercised, \
PASS / FAIL, and the evidence (the quoted task list, the teammate name, or the \
synthesis text). Finish with one line - either \
`swarm self-test: PASS (6/6 checks)` or `swarm self-test: FAIL (n/6 checks)` - \
and, for every failure, the exact text you saw and the file and line in \
`crates/codemason-agent/src/team/swarm.rs` or `leader.rs` you believe is \
responsible. Do not claim a check passed unless you observed it. If the swarm \
cannot start at all, say which guard refused it and stop.";

/// Why [`inject_swarm_team_test_prompt`] refused to start the exercise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwarmTeamTestRefusal {
    /// No session to run the exercise in.
    NoSession,
    /// No model is selected, so no turn can be dispatched.
    NoModel,
    /// A turn is already running (or compaction is), so injecting would
    /// overlap it (FR-016).
    Busy,
    /// The focused session is a sub-agent or team agent, so an injected
    /// message would be diverted to it instead of driving this session.
    FocusedAgent,
}

impl SwarmTeamTestRefusal {
    /// The one-line reason shown to the user.
    ///
    /// Each variant names the command that clears it, because a refusal the
    /// reader cannot act on is no better than a silent no-op.
    #[must_use]
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::NoSession => "there is no active session to run the test in",
            Self::NoModel => "no model is selected - use /model first",
            Self::Busy => "a turn is already running - wait for it to finish, or /cancel it",
            Self::FocusedAgent => {
                "this session is focused on a sub-agent or team agent - clear the focus \
                 (Ctrl+Shift+.) so the test runs in this session"
            }
        }
    }
}

impl App {
    /// Inject `prompt` into the current session as a user turn.
    ///
    /// This is the single injection point for both `/swarm test` and
    /// `/team test`, so the two commands cannot disagree about when the
    /// exercise may start or which refusal a blocked user sees.
    ///
    /// The prompt is dispatched through [`App::dispatch_user_message`], the same
    /// path a typed message takes, so the exercise runs under the session's
    /// normal permissions, model and tool surface rather than a privileged
    /// shortcut.
    ///
    /// # Arguments
    ///
    /// * `command` - the slash command being run (`"team test"`), used to label
    ///   the acknowledgement and the refusal.
    /// * `prompt` - the exercise prompt (see [`TEAM_TEST_PROMPT`] and
    ///   [`SWARM_TEST_PROMPT`]).
    ///
    /// # Returns
    ///
    /// `Ok(())` when the turn was dispatched; `Err` naming the gate that
    /// stopped it otherwise, in which case nothing was queued and the user is
    /// told why in the message window.
    pub(super) fn inject_swarm_team_test_prompt(
        &mut self,
        command: &str,
        prompt: &str,
    ) -> Result<(), SwarmTeamTestRefusal> {
        let refusal = if self.session.session_id.is_none() {
            Some(SwarmTeamTestRefusal::NoSession)
        } else if self.session.selected_model.is_none() {
            Some(SwarmTeamTestRefusal::NoModel)
        } else if self.is_input_blocked() {
            Some(SwarmTeamTestRefusal::Busy)
        } else if self.session.session_id.as_deref().is_some_and(|id| {
            self.is_team_agent_session(id) || self.active_subagent_task(id).is_some()
        }) {
            Some(SwarmTeamTestRefusal::FocusedAgent)
        } else {
            None
        };

        if let Some(refusal) = refusal {
            let reason = refusal.message();
            self.append_assistant_text(&format!(
                "From: /{command}\n\n[err] Self-test not started: {reason}.",
            ));
            self.push_log_no_agent(LogLevel::Warn, format!("/{command} refused: {reason}"));
            return Err(refusal);
        }

        self.append_assistant_text(&format!(
            "From: /{command}\n\nRunning the live self-test now. It drives the real \
             runtime and reports a pass/fail line per step when it finishes.",
        ));
        self.push_log_no_agent(LogLevel::Info, format!("/{command}: injecting self-test"));
        self.dispatch_user_message(prompt.to_string(), Vec::new());
        Ok(())
    }
}
