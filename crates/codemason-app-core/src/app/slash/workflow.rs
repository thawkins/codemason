//! The `/workflow` slash command, and what the app does when a workflow run
//! reports a change.
//!
//! A child of the slash-command dispatcher (`app/slash.rs`), which calls
//! [`App::handle_workflow_command`]. A command never waits for a run: runs
//! report through [`Event::WorkflowRunUpdated`], which also tells the app
//! which session shows a run and answers its permission prompts.
//!
//! Everything here is drawn with [`App::on_report_block`], which stores
//! nothing, so no step result or approval text reaches a model. Here only a
//! typed command approves a step; no tool leads here.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use codemason_agent::event::Event;
use codemason_agent::permission::PermissionRequest;
use codemason_agent::workflow::{
    Decided, DisplayStatus, LoadedWorkflow, PromptMode, Reply as FormReply, RunEnd, RunHandle,
    WorkflowError, WorkflowService, form_of, render, split_inputs, split_note,
};
use codemason_storage::{CancelOutcome, WorkflowRunRow};
use codemason_workflow::Field;

use crate::app::state::{App, LogLevel, WorkflowRunLink};
use crate::workflow_pane::{FormKey, WorkflowSide};

/// What a person types before a subcommand.
const COMMAND: &str = "/workflow";

/// How many runs `/workflow runs` lists.
const SHOWN_RUNS: usize = 20;

/// The status of a run that a live runner advances.
const RUNNING: &str = DisplayStatus::Running.as_str();

/// A reply's text, and the status line that goes with it.
type Reply = (String, &'static str);

const HELP: &str = "## /workflow - multi-agent workflows\n\n\
     A workflow is a file, `.codemason/workflows/<name>.json`, with agents, commands, checks \
     and approvals.\n\n\
     | Command | Description |\n\
     |---|---|\n\
     | `/workflow list` | List the workflows found |\n\
     | `/workflow show <name>` | Show the steps, agents, commands and approvals |\n\
     | `/workflow validate <name>` | Show errors and warnings |\n\
     | `/workflow run <name> [key=value ...]` | Start a run |\n\
     | `/workflow edit [name]` | Change a workflow in the workflow editor, or choose one there |\n\
     | `/workflow new <name>` | Make a workflow in the workflow editor. Nothing is written until \
     you save it |\n\
     | `/workflow runs` | List recent runs |\n\
     | `/workflow status [run]` | Show a run, by default the latest one of this folder |\n\
     | `/workflow view [run]` | Watch a run in the workflow pane, by default the latest one of \
     this folder |\n\
     | `/workflow approve <run> [step] [note]` | Approve a waiting step |\n\
     | `/workflow reject <run> [step] [note]` | Reject a waiting step |\n\
     | `/workflow answer <run> [step]` | Show the form of a waiting step in the workflow pane |\n\
     | `/workflow decline <run> [step]` | Decline the form of a waiting step |\n\
     | `/workflow cancel <run>` | Stop a run |\n\
     | `/workflow resume <run>` | Continue an interrupted run |\n\
     | `/workflow help` | Show this help |\n\n\
     The start of a run's id is enough. The step is needed only when several wait.\n\n\
     `cancel`, `view`, `edit` and `new` work at once, even while an agent answers. The other commands wait for \
     the end of the turn.";

fn usage(form: &str) -> Reply {
    (format!("Usage: `{COMMAND} {form}`"), "workflow: usage")
}

/// `text` split at its first whitespace.
fn first_word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, rest)| (word, rest.trim()))
}

impl App {
    /// Handle the `/workflow` command.
    ///
    /// # Arguments
    ///
    /// * `args` - a subcommand and its arguments; empty means `list`.
    pub(super) async fn handle_workflow_command(&mut self, args: &str) {
        let (sub, rest) = first_word(args);
        let reply = match sub.to_lowercase().as_str() {
            "" | "list" => Ok(self.workflow_list()),
            "show" => self.workflow_show(rest).await,
            "validate" => self.workflow_validate(rest).await,
            "run" => self.workflow_run(rest).await,
            "edit" => Ok(self.workflow_edit(rest)),
            "new" => Ok(self.workflow_new(rest)),
            "runs" => self.workflow_runs_list().await,
            "status" => self.workflow_status(rest).await,
            "view" => self.workflow_view(rest).await,
            "approve" => self.workflow_decide(rest, true).await,
            "reject" => self.workflow_decide(rest, false).await,
            "answer" => self.workflow_answer(rest).await,
            "decline" => self.workflow_decline(rest).await,
            "cancel" => self.workflow_cancel(rest).await,
            "resume" => self.workflow_resume(rest).await,
            "help" | "--help" | "-h" => Ok((HELP.to_string(), "workflow: help")),
            other => Ok((
                format!(
                    "Unknown subcommand {}. Use `{COMMAND} help`.",
                    render::code(other)
                ),
                "workflow: unknown",
            )),
        };
        let (text, status) =
            reply.unwrap_or_else(|e| (render::error(&e), crate::status_text::WORKFLOW_ERROR));
        self.show_workflow_text(&text);
        self.status = status.to_string();
    }

    /// Draw `text` as a message of its own.
    fn show_workflow_text(&mut self, text: &str) {
        self.on_report_block(&format!("From: {COMMAND}\n\n{text}"));
    }

    /// A service for the folder of the current workflow, which can be that of a
    /// window. No command is typed while one is entered, so for a command it is the
    /// folder of the session in which it is typed.
    pub(in crate::app) fn workflow_service(&self) -> WorkflowService {
        WorkflowService::new(Arc::clone(&self.session_processor), self.workflow_folder())
            .with_job_runs_of_any_folder()
    }

    fn workflow_list(&self) -> Reply {
        let (found, unreadable) = self.workflow_service().list();
        (render::list(&found, &unreadable, COMMAND), "workflow: list")
    }

    /// Load the workflow `name` off the thread that handles keys: its folder search
    /// and the blueprints of its Team steps read files.
    async fn load_off_thread(&self, name: &str) -> Result<LoadedWorkflow, WorkflowError> {
        let service = Arc::new(self.workflow_service());
        let name = name.to_string();
        crate::app::workflow_pane::blocking(&service, move |service| service.load(&name)).await?
    }

    async fn workflow_show(&self, name: &str) -> Result<Reply, WorkflowError> {
        if name.is_empty() {
            return Ok(usage("show <name>"));
        }
        let loaded = self.load_off_thread(name).await?;
        Ok((render::show(&loaded), "workflow: show"))
    }

    async fn workflow_validate(&self, name: &str) -> Result<Reply, WorkflowError> {
        if name.is_empty() {
            return Ok(usage("validate <name>"));
        }
        let loaded = self.load_off_thread(name).await?;
        let text = format!(
            "Workflow {} has no errors.\n\n{}",
            render::code(&loaded.workflow.name),
            render::warnings(&loaded)
        );
        Ok((text, "workflow: valid"))
    }

    async fn workflow_run(&mut self, args: &str) -> Result<Reply, WorkflowError> {
        let (name, inputs) = first_word(args);
        if name.is_empty() {
            return Ok(usage("run <name> [key=value ...]"));
        }
        let service = self.workflow_service();
        let loaded = self.load_off_thread(name).await?;
        let declared: Vec<&str> = loaded.workflow.inputs.keys().map(String::as_str).collect();
        let inputs = split_inputs(inputs, &declared)?;
        let starter = self.session.session_id.clone();
        let handle = service
            .start(&loaded, inputs, starter.as_deref(), PromptMode::Ask)
            .await?;
        // Starting is the consent, so what was agreed to comes first.
        let mut text = format!(
            "Workflow {} uses:\n\n{}{}{}",
            render::code(&loaded.workflow.name),
            render::steps_of(&loaded),
            render::cost_limit(&loaded.workflow, &service.unpriced_in(&loaded)),
            render::warnings(&loaded)
        );
        let run = render::short_run_id(&handle.run_id);
        text.push_str(&format!(
            "Started run `{run}`. Its progress is shown here. See `{COMMAND} status {run}`, or \
             stop it with `{COMMAND} cancel {run}`."
        ));
        let id = handle.run_id.clone();
        self.follow_workflow_run(service, handle).await;
        self.open_workflow_pane(Some(id));
        self.workflow_pane.asked_for = true;
        Ok((text, "workflow: started"))
    }

    /// Open the workflow editor, which itself says what is wrong with a file.
    fn workflow_edit(&mut self, name: &str) -> Reply {
        let text = if name.is_empty() {
            self.open_workflow_editor();
            "See the Workflow tab.".to_string()
        } else {
            self.edit_workflow(name.to_string());
            format!("See {} in {}.", render::code(name), self.where_it_opens())
        };
        (text, "workflow: edit")
    }

    fn workflow_new(&mut self, name: &str) -> Reply {
        if name.is_empty() {
            return usage("new <name>");
        }
        self.new_workflow(name.to_string());
        let text = format!(
            "See {} in {}. Nothing is written until you save it.",
            render::code(name),
            self.where_it_opens()
        );
        (text, "workflow: new")
    }

    /// Where a file that is being opened is shown. Which one it is comes out later.
    const fn where_it_opens(&self) -> &'static str {
        if self.has_several_workflows() {
            "the Workflow tab, or in the window that has it already"
        } else {
            "the Workflow tab"
        }
    }

    async fn workflow_runs_list(&self) -> Result<Reply, WorkflowError> {
        let runs = self.workflow_service().runs(SHOWN_RUNS).await?;
        Ok((render::runs(&runs, COMMAND), "workflow: runs"))
    }

    async fn workflow_status(&self, run: &str) -> Result<Reply, WorkflowError> {
        let run = (!run.is_empty()).then_some(run);
        let report = self.workflow_service().status(run).await?;
        Ok((render::status(&report, COMMAND), "workflow: status"))
    }

    /// Show a run in the window that shows it already, else in the Workflow tab.
    /// Without a run the tab itself finds the newest one of this folder, and says so
    /// when there is none.
    async fn workflow_view(&mut self, run: &str) -> Result<Reply, WorkflowError> {
        if run.is_empty() {
            self.open_workflow_pane(None);
            self.workflow_pane.asked_for = true;
            let text = "The Workflow tab shows the latest run of this folder.";
            return Ok((text.to_string(), "workflow: view"));
        }
        let id = self.workflow_service().status(Some(run)).await?.run.id;
        if let Some(window) = self.workflow_window_with_run(&id) {
            self.bring_workflow_to_front(window, WorkflowSide::Run);
            let run = render::short_run_id(&id);
            let text = format!("Run `{run}` is shown in a window of its own.");
            return Ok((text, "workflow: view"));
        }
        let text = format!(
            "The Workflow tab shows run `{}`.",
            render::short_run_id(&id)
        );
        self.open_workflow_pane(Some(id));
        self.workflow_pane.asked_for = true;
        Ok((text, "workflow: view"))
    }

    async fn workflow_decide(&mut self, args: &str, approve: bool) -> Result<Reply, WorkflowError> {
        let (verb, done) = if approve {
            ("approve", "Approved")
        } else {
            ("reject", "Rejected")
        };
        let (run, words) = first_word(args);
        if run.is_empty() {
            return Ok(usage(&format!("{verb} <run> [step] [note]")));
        }
        let service = self.workflow_service();
        let before = service.status(Some(run)).await?;
        let id = before.run.id;
        let waiting: Vec<String> = before.waiting.into_iter().map(|w| w.step).collect();
        let (step, note) = split_note(&waiting, words);
        let decided = service
            .decide(&id, step, None, approve, note, PromptMode::Ask)
            .await?;
        // Without a step, the only one that waited was decided.
        let step = step.or(waiting.first().map(String::as_str));
        self.after_decision(service, &id, step.unwrap_or("step"), done, decided)
            .await
    }

    /// Show the form of a waiting step, where a person fills it in.
    async fn workflow_answer(&mut self, args: &str) -> Result<Reply, WorkflowError> {
        let (run, step) = first_word(args);
        if run.is_empty() || step.contains(char::is_whitespace) {
            return Ok(usage("answer <run> [step]"));
        }
        let report = self.workflow_service().status(Some(run)).await?;
        let form = report
            .waiting
            .iter()
            .map(|waiting| &waiting.step)
            .find(|it| (step.is_empty() || *it == step) && form_of(&report.run, it).is_some());
        let Some(form) = form else {
            return Err(WorkflowError::Refused(format!(
                "no such form waits in this run.\n\n{}",
                render::status(&report, COMMAND)
            )));
        };
        let reply = self.workflow_view(&report.run.id).await?;
        self.select_step_of_run(&report.run.id, form);
        Ok(reply)
    }

    async fn workflow_decline(&mut self, args: &str) -> Result<Reply, WorkflowError> {
        let (run, step) = first_word(args);
        if run.is_empty() || step.contains(char::is_whitespace) {
            return Ok(usage("decline <run> [step]"));
        }
        let step = (!step.is_empty()).then_some(step);
        let service = self.workflow_service();
        let before = service.status(Some(run)).await?;
        let id = before.run.id;
        let decided = service
            .answer(&id, step, None, FormReply::Decline, PromptMode::Ask)
            .await?;
        let only = before.waiting.first().map(|waiting| waiting.step.as_str());
        let step = step.or(only).unwrap_or("step");
        self.after_decision(service, &id, step, "Declined", decided)
            .await
    }

    /// Follow a run that continues after a decision, and say what became of it.
    ///
    /// # Arguments
    ///
    /// * `service` - what has stored the decision.
    /// * `id` - the run.
    /// * `done` - what the person did with `step`, such as `Approved`.
    async fn after_decision(
        &mut self,
        service: WorkflowService,
        id: &str,
        step: &str,
        done: &str,
        decided: Decided,
    ) -> Result<Reply, WorkflowError> {
        let (short, step) = (render::short_run_id(id), render::code(step));
        Ok(match decided {
            Decided::Continued(handle) => {
                self.follow_workflow_run(service, handle).await;
                (
                    format!("{done} {step}. Run `{short}` continues here."),
                    "workflow: continued",
                )
            }
            Decided::NeedsResume => (
                format!(
                    "{done} {step}. Run `{short}` was interrupted and uses this once you \
                     continue it with `{COMMAND} resume {short}`, which runs its unfinished \
                     steps again."
                ),
                "workflow: interrupted",
            ),
            Decided::Stored => {
                // The runner can be in another process, whose events do not
                // reach this app, so the reply shows what is stored now.
                let report = service.status(Some(id)).await?;
                if !matches!(
                    report.status,
                    DisplayStatus::Running | DisplayStatus::Waiting
                ) {
                    self.forget_workflow_run(&report.run.run_session_id);
                }
                // Nor do they tell the session map, which has the run as waiting.
                self.read_waiting_runs();
                (
                    format!(
                        "{done} {step}. The decision is stored for the process that runs \
                         `{short}`. If that is not this app, its progress is not shown here.\n\n{}",
                        render::status(&report, COMMAND)
                    ),
                    "workflow: decision stored",
                )
            }
        })
    }

    async fn workflow_cancel(&mut self, run: &str) -> Result<Reply, WorkflowError> {
        if run.is_empty() {
            return Ok(usage("cancel <run>"));
        }
        let service = self.workflow_service();
        let outcome = service.cancel(run).await?;
        let report = service.status(Some(run)).await?;
        let id = render::short_run_id(&report.run.id);
        Ok(match outcome {
            CancelOutcome::Requested => (
                format!(
                    "Run `{id}` was asked to stop. See `{COMMAND} status {id}` for whether it has."
                ),
                "workflow: cancel requested",
            ),
            CancelOutcome::Cancelled => {
                self.forget_workflow_run(&report.run.run_session_id);
                (format!("Run `{id}` is cancelled."), "workflow: cancelled")
            }
            CancelOutcome::AlreadyEnded => (
                format!("Run `{id}` has already ended: {}.", report.status.as_str()),
                "workflow: already ended",
            ),
        })
    }

    async fn workflow_resume(&mut self, run: &str) -> Result<Reply, WorkflowError> {
        if run.is_empty() {
            return Ok(usage("resume <run>"));
        }
        let service = self.workflow_service();
        let handle = service.resume(run, PromptMode::Ask).await?;
        let id = render::short_run_id(&handle.run_id);
        self.follow_workflow_run(service, handle).await;
        Ok((
            format!("Run `{id}` continues here. Its unfinished steps run again."),
            "workflow: resumed",
        ))
    }

    /// Show the run of `handle` in the focused session, and send its real
    /// state there when this process loses it, which no event tells.
    ///
    /// The session need not be the one that started the run: that one can be
    /// closed by now, and then nobody would see the run's permission prompts.
    async fn follow_workflow_run(&mut self, service: WorkflowService, handle: RunHandle) {
        let run = match service.status(Some(&handle.run_id)).await {
            Ok(report) => report.run,
            Err(e) => {
                // The run goes on, and its events lead to the session that
                // started it.
                tracing::warn!(run = %handle.run_id, error = %e, "cannot follow a workflow run");
                return;
            }
        };
        // Steps of an earlier runner are over.
        self.forget_workflow_run(&run.run_session_id);
        let viewer = self.session.session_id.clone().unwrap_or_default();
        self.link_workflow_run(service, handle, run, &viewer);
    }

    /// Show the run of `handle` in the session `viewer`, and send its real
    /// state there when this process loses it, which no event tells.
    ///
    /// Keeps the steps and prompts known of the run: its runner can have
    /// reported some already.
    ///
    /// # Arguments
    ///
    /// * `service` - reads the run once its runner has stopped.
    /// * `handle` - the runner.
    /// * `run` - the run as stored after that runner claimed it.
    /// * `viewer` - the session to show it in.
    pub(in crate::app) fn link_workflow_run(
        &mut self,
        service: WorkflowService,
        handle: RunHandle,
        run: WorkflowRunRow,
        viewer: &str,
    ) {
        let starter = run.starter_session_id.as_ref();
        let starter = starter.unwrap_or(&run.run_session_id).clone();
        let link = WorkflowRunLink::new(viewer, &starter);
        let lost = Arc::clone(&link.lost);
        self.workflow_runs.insert(run.run_session_id.clone(), link);
        let event_bus = Arc::clone(&self.event_bus);
        tokio::spawn(async move {
            let end = handle.wait().await;
            match end {
                RunEnd::LostOwnership | RunEnd::Panicked => {}
                RunEnd::Completed | RunEnd::Failed { .. } | RunEnd::Cancelled | RunEnd::Waiting => {
                    return;
                }
            }
            lost.store(true, Ordering::Relaxed);
            if end == RunEnd::Panicked {
                // The runner recorded and said nothing, so nobody else tells.
                event_bus.publish(Event::WorkflowRunUpdated {
                    session_id: starter,
                    run_id: run.id,
                    run_session_id: run.run_session_id,
                    workflow: run.name,
                    step_id: None,
                    step_session_id: None,
                    item: None,
                    status: DisplayStatus::Interrupted.as_str().to_string(),
                    message: Some("The runner of this run stopped unexpectedly.".to_string()),
                });
                return;
            }
            let (status, message) = match service.status(Some(&run.id)).await {
                Ok(report) => match report.status {
                    // Still owned by the runner that stopped: storage failed
                    // it, and it has told so itself.
                    DisplayStatus::Running | DisplayStatus::Interrupted
                        if report.run.owner == run.owner =>
                    {
                        return;
                    }
                    DisplayStatus::Running => (
                        DisplayStatus::Running,
                        Some(
                            "Another process advances the run now. Its progress is not shown \
                             here. If that process stops, the run can be resumed in about a \
                             minute."
                                .to_string(),
                        ),
                    ),
                    DisplayStatus::Interrupted => (
                        DisplayStatus::Interrupted,
                        Some("Nothing advances the run.".to_string()),
                    ),
                    status @ (DisplayStatus::Waiting
                    | DisplayStatus::Completed
                    | DisplayStatus::Failed
                    | DisplayStatus::Cancelled) => (status, None),
                },
                Err(e) => (
                    DisplayStatus::Interrupted,
                    Some(format!(
                        "This app no longer advances the run, and cannot read its state: {e}"
                    )),
                ),
            };
            event_bus.publish(Event::WorkflowRunUpdated {
                session_id: starter,
                run_id: run.id,
                run_session_id: run.run_session_id,
                workflow: run.name,
                step_id: None,
                step_session_id: None,
                item: None,
                status: status.as_str().to_string(),
                message,
            });
        });
    }

    /// The fields of `step` of the run `run_id`, when it is a form.
    fn form_of_run(&self, run_id: &str, step: &str) -> Option<Vec<Field>> {
        match self.storage.workflow_run(run_id) {
            Ok(run) => form_of(&run?, step),
            Err(e) => {
                tracing::warn!(error = %e, "workflow run not read");
                None
            }
        }
    }

    /// Drop what routes the prompts of the run in `run_session` to a session.
    pub(in crate::app) fn forget_workflow_run(&mut self, run_session: &str) {
        self.workflow_runs.remove(run_session);
        self.workflow_approvals
            .retain(|(run, _)| run != run_session);
        self.forget_workflow_steps(run_session);
        self.withdraw_ended_workflow_prompts();
    }

    fn forget_workflow_steps(&mut self, run_session: &str) {
        self.workflow_steps.retain(|_, (run, _)| run != run_session);
    }

    /// Remove the permission prompts of workflow steps and runs that have
    /// ended, in every open session. Nobody waits for the answers any more,
    /// and a queued prompt locks the input.
    pub(in crate::app) fn withdraw_ended_workflow_prompts(&mut self) {
        let (runs, steps) = (&self.workflow_runs, &self.workflow_steps);
        let open = |request: &PermissionRequest| {
            let session = |key| request.metadata.get(key).and_then(|id| id.as_str());
            session("workflow_run_session").is_none_or(|run| runs.contains_key(run))
                && session("workflow_step_session").is_none_or(|step| steps.contains_key(step))
        };
        for view in self.background.iter_mut() {
            view.permission_queue.retain(open);
        }
        let before = self.session.permission_queue.len();
        self.session.permission_queue.retain(open);
        if self.session.permission_queue.len() == before {
            return;
        }
        if self.session.permission_queue.is_empty() {
            self.status_after_permissions(false);
        }
    }

    /// The session that shows the run in `run_session`: where someone last
    /// started or continued it here, or its `starter` when that session is not
    /// open. While an action of a workflow continues the run, the session where that
    /// was requested.
    pub(crate) fn workflow_viewer<'a>(&'a self, run_session: &str, starter: &'a str) -> &'a str {
        let linked = || Some(self.workflow_runs.get(run_session)?.viewer.as_str());
        self.continuing_viewer(run_session)
            .or_else(linked)
            .filter(|viewer| self.is_open_session(viewer))
            .unwrap_or(starter)
    }

    /// Handle an [`Event::WorkflowRunUpdated`] about the item `number` of a For each
    /// step. It says nothing in the session: a list can have hundreds of items.
    ///
    /// # Arguments
    ///
    /// The fields of the event.
    pub(in crate::app) fn on_workflow_item_updated(
        &mut self,
        run_id: &str,
        run_session: &str,
        workflow: &str,
        step: &str,
        number: u32,
        item_session: Option<&str>,
        status: &str,
    ) {
        self.read_workflow_runs_again();
        let Some(session) = item_session else {
            return;
        };
        if status == RUNNING {
            let run = render::short_run_id(run_id);
            let label = format!("{workflow} / {step}, item {number} (run {run})");
            self.workflow_steps
                .insert(session.to_string(), (run_session.to_string(), label));
        } else {
            self.workflow_steps.remove(session);
        }
    }

    /// Handle [`Event::WorkflowRunUpdated`]: keep track of the sessions of the
    /// run, and show the change if the focused session shows the run.
    ///
    /// # Arguments
    ///
    /// The fields of the event.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn on_workflow_run_updated(
        &mut self,
        session_id: &str,
        run_id: &str,
        run_session: &str,
        workflow: &str,
        step: Option<&str>,
        step_session: Option<&str>,
        status: &str,
        message: Option<&str>,
    ) {
        self.read_workflow_runs_again();
        self.read_waiting_runs();
        let viewer = self.workflow_viewer(run_session, session_id).to_string();
        let run = render::short_run_id(run_id);
        if let Some(step) = step {
            let approval = (run_session.to_string(), step.to_string());
            if status == DisplayStatus::Waiting.as_str() {
                // Once for the run, however many of its steps wait.
                if !self.workflow_run_waits(run_session) {
                    self.call_for_waiting_run(run_session);
                }
                self.workflow_approvals.insert(approval);
            } else {
                self.workflow_approvals.remove(&approval);
                let is_of_step = |form: &FormKey| form.run == run_session && form.step == step;
                self.workflow_forms.retain(|form, _| !is_of_step(form));
            }
            self.note_whether_run_waits(run_session);
        }
        match (step, step_session) {
            // Only the report of a lost run has a message.
            (None, _) if status == RUNNING && message.is_some() => {
                let link = self.workflow_runs.get(run_session);
                if link.is_some_and(|link| !link.lost.load(Ordering::Relaxed)) {
                    // Continued here since then; the new runner reports.
                    return;
                }
                self.forget_workflow_run(run_session);
            }
            // A run from the command line has no session that started it.
            (None, _) if status == RUNNING => {
                if viewer != run_session {
                    self.workflow_runs
                        .entry(run_session.to_string())
                        .or_insert_with(|| WorkflowRunLink::new(&viewer, session_id));
                }
            }
            // The link stays: this can arrive after someone continued the run,
            // and must not undo where that run is shown.
            (None, _) if status == DisplayStatus::Waiting.as_str() => {
                self.forget_workflow_steps(run_session);
            }
            (None, _) => {
                // An interrupted run can go on.
                if status != DisplayStatus::Interrupted.as_str() {
                    self.note_workflow_run_end(run_session);
                }
                self.forget_workflow_run(run_session);
            }
            (Some(step), Some(session)) if status == RUNNING => {
                let label = format!("{workflow} / {step} (run {run})");
                self.workflow_steps
                    .insert(session.to_string(), (run_session.to_string(), label));
            }
            (Some(_), Some(session)) => {
                self.workflow_steps.remove(session);
            }
            (Some(_), None) => {}
        }

        let part = step.map_or_else(String::new, |step| format!(" / {step}"));
        self.push_log_no_agent(
            LogLevel::Info,
            format!("workflow {workflow}{part} ({run}): {status}"),
        );
        if !self.is_current_session(&viewer) || (status == RUNNING && message.is_none()) {
            return;
        }
        let text = match (step, message) {
            (Some(step), Some(message)) if status == DisplayStatus::Waiting.as_str() => {
                match self.form_of_run(run_id, step) {
                    Some(fields) => render::form(workflow, run_id, step, message, &fields, COMMAND),
                    None => render::approval(workflow, run_id, step, message, COMMAND),
                }
            }
            (step, message) => {
                let part = step.map_or_else(String::new, |s| format!(", step {}", render::code(s)));
                let mut text = format!(
                    "Workflow {} (run `{run}`){part}: **{status}**",
                    render::code(workflow)
                );
                match message {
                    Some(message) => text.push_str(&format!("\n\n{}", render::block(message))),
                    None => text.push('.'),
                }
                if step.is_none() && status == DisplayStatus::Interrupted.as_str() {
                    text.push_str(&format!(
                        "\nOnce a minute has passed since the run last reported, continue it \
                         with `{COMMAND} resume {run}`."
                    ));
                }
                text
            }
        };
        self.show_workflow_text(&text);
    }
}
