//! `cdmn workflow`: list, run, approve, cancel and resume workflows from a
//! shell. The same words as `/workflow` in the app, over the same
//! [`WorkflowService`].
//!
//! A command that advances a run stays in the foreground until the run ends
//! or waits for an approval. It never asks for permission: without `--yes` a
//! command step that needs it fails.
//!
//! Exit codes: 0 completed, or done for a command that advances no run; 1 the
//! run failed, was cancelled or was lost to another process; 2 usage or
//! validation error; 3 waiting for approval; 130 interrupted with Ctrl+C.
//!
//! Dependencies: [`codemason_agent::workflow`], whose `render` makes text from
//! workflow files and models safe to print.

use std::collections::BTreeMap;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::workflow::{
    CancelOutcome, Decided, DisplayStatus, InputError, PromptMode, RunEnd, RunHandle,
    WorkflowError, WorkflowService, render, split_note,
};
use codemason_app_core::app::quit::MCP_SHUTDOWN_TIMEOUT;
use codemason_types::sanitize_terminal::sanitize_terminal;

use tokio::sync::Notify;

use crate::cli::CliExit;
use crate::cli_out::{cliprint, cliprint_err, cliprintln, cliprintln_err};

/// What a person types before a subcommand.
const COMMAND: &str = "cdmn workflow";

/// How many runs `runs` lists.
const SHOWN_RUNS: usize = 20;

/// How long the steps of an interrupted run may take to stop. Its runner
/// notices at its next heartbeat, after at most two seconds. The end of the
/// process stops what is left.
const STEPS_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long stopping the running commands may hold up the second Ctrl+C.
const FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// Sub-commands for the `workflow` namespace.
#[derive(Subcommand)]
pub enum WorkflowCommand {
    /// List the workflows found
    List,
    /// Show the steps, agents, commands and approvals of a workflow
    Show {
        /// Workflow name
        name: String,
    },
    /// Show the errors and warnings of a workflow
    Validate {
        /// Workflow name
        name: String,
    },
    /// Start a run and follow it until it ends or waits for an approval
    Run {
        /// Workflow name
        name: String,
        /// Inputs; a value may contain spaces
        #[arg(value_name = "KEY=VALUE")]
        inputs: Vec<String>,
    },
    /// List recent runs
    Runs,
    /// Show a run
    Status {
        /// Run id or the start of it (default: the latest run of this folder)
        run: Option<String>,
    },
    /// Approve a waiting step and continue the run (needs a terminal)
    Approve(Decision),
    /// Reject a waiting step and continue the run (needs a terminal)
    Reject(Decision),
    /// Stop a run
    Cancel {
        /// Run id or the start of it
        run: String,
    },
    /// Continue an interrupted run; its unfinished steps run again
    Resume {
        /// Run id or the start of it
        run: String,
    },
}

/// What `approve` and `reject` decide.
#[derive(clap::Args)]
pub struct Decision {
    /// Run id or the start of it
    run: String,
    /// The step, needed only when several wait, and a note for later steps
    #[arg(value_name = "STEP_AND_NOTE")]
    words: Vec<String>,
}

/// Standard error without control characters, for the log: it quotes text from
/// workflow files. The formatter writes one whole event at a time, so no
/// character is split between two writes.
pub struct CleanStderr;

impl std::io::Write for CleanStderr {
    fn write(&mut self, event: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(event);
        std::io::stderr().write_all(sanitize_terminal(&text).as_bytes())?;
        Ok(event.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

/// Run a `cdmn workflow` subcommand.
///
/// # Arguments
///
/// * `command` - the parsed subcommand.
/// * `processor` - runs the steps; its `auto_approve` is `--yes`.
/// * `working_dir` - where workflows are looked up and new runs work.
///
/// # Errors
///
/// A [`CliExit`] with one of the exit codes in the module docs. What happened
/// has been printed by then.
pub async fn run(
    command: WorkflowCommand,
    processor: Arc<SessionProcessor>,
    working_dir: PathBuf,
) -> Result<()> {
    let service = WorkflowService::new(Arc::clone(&processor), working_dir);
    let exit = execute(command, &service).await.unwrap_or_else(|e| {
        cliprint_err!("{}", render::error(&e));
        Some(exit_for(&e))
    });
    if tokio::time::timeout(MCP_SHUTDOWN_TIMEOUT, processor.shutdown_mcp())
        .await
        .is_err()
    {
        tracing::warn!("MCP servers did not stop in time; exiting anyway");
    }
    exit.map_or(Ok(()), |exit| Err(exit.into()))
}

/// The exit code for a request that failed.
fn exit_for(error: &WorkflowError) -> CliExit {
    match error {
        WorkflowError::Internal(_) => CliExit::failure(),
        WorkflowError::NotFound(_)
        | WorkflowError::InvalidName(_)
        | WorkflowError::Io { .. }
        | WorkflowError::Parse { .. }
        | WorkflowError::Invalid(_)
        | WorkflowError::Input(_)
        | WorkflowError::UnknownRun(_)
        | WorkflowError::AmbiguousRun(_)
        | WorkflowError::Refused(_) => CliExit::usage(),
    }
}

/// Do what `command` asks and print the answer. Returns the exit code, or
/// `None` for success.
async fn execute(
    command: WorkflowCommand,
    service: &WorkflowService,
) -> Result<Option<CliExit>, WorkflowError> {
    match command {
        WorkflowCommand::List => {
            let (found, unreadable) = service.list();
            cliprint!("{}", render::list(&found, &unreadable, COMMAND));
        }
        WorkflowCommand::Show { name } => {
            cliprint!("{}", render::show(&service.load(&name)?));
        }
        WorkflowCommand::Validate { name } => {
            let loaded = service.load(&name)?;
            let name = render::code(&loaded.workflow.name);
            cliprintln!("Workflow {name} has no errors.\n");
            cliprint!("{}", render::warnings(&loaded));
        }
        WorkflowCommand::Run { name, inputs } => return start(service, &name, &inputs).await,
        WorkflowCommand::Runs => {
            let runs = service.runs(SHOWN_RUNS).await?;
            cliprint!("{}", render::runs(&runs, COMMAND));
        }
        WorkflowCommand::Status { run } => {
            let report = service.status(run.as_deref()).await?;
            cliprint!("{}", render::status(&report, COMMAND));
        }
        WorkflowCommand::Approve(decision) => return decide(service, &decision, true).await,
        WorkflowCommand::Reject(decision) => return decide(service, &decision, false).await,
        WorkflowCommand::Cancel { run } => return cancel(service, &run).await,
        WorkflowCommand::Resume { run } => {
            let ctrl_c = listen_for_ctrl_c();
            let handle = service.resume(&run, PromptMode::Never).await?;
            let id = render::short_run_id(&handle.run_id);
            cliprintln!("Run `{id}` continues here. Its unfinished steps run again.\n");
            return Ok(follow(service, handle, &ctrl_c).await);
        }
    }
    Ok(None)
}

/// The inputs typed after the workflow name, one `name=value` per argument.
///
/// An argument that starts with a declared `name=` begins an input, and its
/// whole text after the `=` is the value: the shell's quoting is kept, so
/// `"goal=compare x=1"` is one input. An argument that does not begin an input
/// continues the value before it, for `goal=add a page` typed without quotes.
///
/// # Errors
///
/// [`InputError::LeadingText`] for text before the first input, or
/// [`InputError::Repeated`] for an input given twice.
fn inputs_from_args(
    args: &[String],
    declared: &[&str],
) -> Result<BTreeMap<String, String>, InputError> {
    let mut values: Vec<(&str, String)> = Vec::new();
    for arg in args {
        let named = arg
            .split_once('=')
            .and_then(|(name, value)| declared.iter().find(|d| **d == name).map(|d| (*d, value)));
        match (named, values.last_mut()) {
            (Some((name, value)), _) => values.push((name, value.to_string())),
            (None, Some((_, value))) => {
                value.push(' ');
                value.push_str(arg);
            }
            (None, None) => return Err(InputError::LeadingText(arg.clone())),
        }
    }
    let mut inputs = BTreeMap::new();
    for (name, value) in values {
        if inputs
            .insert(name.to_string(), value.trim().to_string())
            .is_some()
        {
            return Err(InputError::Repeated(name.to_string()));
        }
    }
    Ok(inputs)
}

async fn start(
    service: &WorkflowService,
    name: &str,
    inputs: &[String],
) -> Result<Option<CliExit>, WorkflowError> {
    let loaded = service.load(name)?;
    let declared: Vec<&str> = loaded.workflow.inputs.keys().map(String::as_str).collect();
    let inputs = inputs_from_args(inputs, &declared)?;
    // Starting is the consent, so what is agreed to comes first.
    cliprintln!(
        "Workflow {} uses:\n\n{}{}",
        render::code(&loaded.workflow.name),
        render::steps(&loaded.workflow),
        render::warnings(&loaded)
    );
    let ctrl_c = listen_for_ctrl_c();
    let handle = service
        .start(&loaded, inputs, None, PromptMode::Never)
        .await?;
    let id = render::short_run_id(&handle.run_id);
    cliprintln!(
        "Started run `{id}`. Interrupt it with Ctrl+C, or end it with `{COMMAND} cancel {id}`.\n"
    );
    Ok(follow(service, handle, &ctrl_c).await)
}

/// Whether this command is what a terminal is busy with. The shell of an agent
/// has no terminal. It can open the one that codemason was started in, but it
/// runs in a process group of its own, which is never in the foreground there.
fn is_typed_by_a_person() -> bool {
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    if !(stdin.is_terminal() && stdout.is_terminal()) {
        return false;
    }
    #[cfg(unix)]
    {
        rustix::termios::tcgetpgrp(&stdin).is_ok_and(|group| group == rustix::process::getpgrp())
    }
    #[cfg(not(unix))]
    true
}

async fn decide(
    service: &WorkflowService,
    decision: &Decision,
    approve: bool,
) -> Result<Option<CliExit>, WorkflowError> {
    // Only a person decides, so this comes before anything is looked up.
    if !is_typed_by_a_person() {
        cliprintln_err!(
            "Only a person can approve or reject a step. Run this command in the foreground of a \
             terminal, without redirecting its input or output."
        );
        return Ok(Some(CliExit::usage()));
    }
    let before = service.status(Some(&decision.run)).await?;
    let id = before.run.id;
    let waiting: Vec<String> = before.waiting.into_iter().map(|w| w.step).collect();
    let words = decision.words.join(" ");
    let (step, note) = split_note(&waiting, &words);
    let ctrl_c = listen_for_ctrl_c();
    let decided = service
        .decide(&id, step, None, approve, note, PromptMode::Never)
        .await?;

    let short = render::short_run_id(&id);
    let done = if approve { "Approved" } else { "Rejected" };
    // Without a step, the only one that waited was decided.
    let step = step.or(waiting.first().map(String::as_str));
    let step = render::code(step.unwrap_or("step"));
    match decided {
        Decided::Continued(handle) => {
            cliprintln!("{done} {step}. Run `{short}` continues here.\n");
            return Ok(follow(service, handle, &ctrl_c).await);
        }
        Decided::Stored => cliprintln!(
            "{done} {step}. The process that runs `{short}` continues it. See `{COMMAND} status \
             {short}`."
        ),
        Decided::NeedsResume => cliprintln!(
            "{done} {step}. Run `{short}` was interrupted and uses this once you continue it with \
             `{COMMAND} resume {short}`, which runs its unfinished steps again."
        ),
    }
    Ok(None)
}

async fn cancel(service: &WorkflowService, run: &str) -> Result<Option<CliExit>, WorkflowError> {
    let outcome = service.cancel(run).await?;
    let report = service.status(Some(run)).await?;
    let id = render::short_run_id(&report.run.id);
    match outcome {
        CancelOutcome::Requested => cliprintln!(
            "Run `{id}` was asked to stop. See `{COMMAND} status {id}` for whether it has."
        ),
        CancelOutcome::Cancelled => cliprintln!("Run `{id}` is cancelled."),
        CancelOutcome::AlreadyEnded => {
            let status = report.status.as_str();
            cliprintln_err!("Run `{id}` has already ended: {status}.");
            return Ok(Some(CliExit::usage()));
        }
    }
    Ok(None)
}

/// Listen for Ctrl+C from now on, in place of its default of ending the
/// process. The first press notifies, and is kept until someone waits for it.
/// The second ends the running commands and the process at once.
///
/// The commands of the steps do not get Ctrl+C themselves: they could end, and
/// be stored as failed, before the run is interrupted.
fn listen_for_ctrl_c() -> Arc<Notify> {
    let pressed = Arc::new(Notify::new());
    // Unlike `tokio::signal::ctrl_c`, these listen before they are first
    // polled, so no press is missed.
    #[cfg(unix)]
    let presses = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt());
    #[cfg(windows)]
    let presses = tokio::signal::windows::ctrl_c();
    match presses {
        Ok(mut presses) => {
            codemason_tools_core::bash::handle_ctrl_c_here();
            let first = Arc::clone(&pressed);
            tokio::spawn(async move {
                if presses.recv().await.is_some() {
                    first.notify_one();
                }
                if presses.recv().await.is_some() {
                    codemason_tools_core::bash::kill_running_commands(FORCED_STOP_TIMEOUT);
                    crate::stamp_forced_exit();
                    std::process::exit(CliExit::interrupted().code);
                }
            });
        }
        Err(e) => tracing::warn!(error = %e, "Ctrl+C ends this process without a message"),
    }
    pressed
}

/// Wait for the run of `handle` and print how it ended. Returns the exit code,
/// or `None` when the run completed.
///
/// # Arguments
///
/// * `ctrl_c` - from [`listen_for_ctrl_c`]; interrupts the run.
async fn follow(
    service: &WorkflowService,
    mut handle: RunHandle,
    ctrl_c: &Notify,
) -> Option<CliExit> {
    let id = handle.run_id.clone();
    let owner = match service.status(Some(&id)).await {
        Ok(report) => report.run.owner,
        // The run goes on; only the message about losing it is less exact.
        Err(e) => {
            tracing::warn!(run = %id, error = %e, "cannot read a workflow run");
            None
        }
    };
    let end = tokio::select! {
        biased;
        end = handle.ended() => Some(end),
        () = ctrl_c.notified() => None,
    };
    let end = match end {
        Some(end) => end,
        None => match interrupt(service, &mut handle).await {
            Some(end) => end,
            None => return Some(CliExit::interrupted()),
        },
    };
    let exit = match end {
        RunEnd::Completed => None,
        RunEnd::Failed { .. } | RunEnd::Cancelled => Some(CliExit::failure()),
        RunEnd::Waiting => Some(CliExit::waiting()),
        RunEnd::LostOwnership => {
            cliprint_err!("{}", lost_run(service, &id, owner).await);
            return Some(CliExit::failure());
        }
        RunEnd::Panicked => {
            let short = render::short_run_id(&id);
            cliprintln_err!(
                "Run `{short}` is interrupted: its runner stopped unexpectedly. Once about a \
                 minute has passed, continue it with `{COMMAND} resume {short}`."
            );
            return Some(CliExit::failure());
        }
    };
    match service.status(Some(&id)).await {
        Ok(report) => cliprint!("{}", render::status(&report, COMMAND)),
        Err(e) => cliprint_err!("{}", render::error(&e)),
    }
    exit
}

/// Interrupt the run of `handle` after Ctrl+C, say so, and stop its steps.
/// Returns how the run ended when that came first.
async fn interrupt(service: &WorkflowService, handle: &mut RunHandle) -> Option<RunEnd> {
    let id = render::short_run_id(&handle.run_id);
    // Before anything is said: the runner records nothing more after this.
    match service.interrupt(handle).await {
        Ok(true) => cliprintln_err!(
            "Run `{id}` is interrupted. Once this command has exited, continue it with `{COMMAND} \
             resume {id}`, which runs its unfinished steps again."
        ),
        Ok(false) => return Some(handle.ended().await),
        Err(e) => cliprintln_err!(
            "Run `{id}` stops here, but that could not be stored. See `{COMMAND} status {id}` in \
             about a minute.\n\n{}",
            render::error(&e)
        ),
    }
    if tokio::time::timeout(STEPS_STOP_TIMEOUT, handle.ended())
        .await
        .is_err()
    {
        tracing::warn!(run = %handle.run_id, "the steps did not stop in time; exiting anyway");
    }
    None
}

/// Why this process no longer advances the run `id`, and what to do now.
///
/// # Arguments
///
/// * `owner` - the stored owner while this process advanced the run, if known.
async fn lost_run(service: &WorkflowService, id: &str, owner: Option<String>) -> String {
    let short = render::short_run_id(id);
    let resume = format!("`{COMMAND} resume {short}`");
    let report = match service.status(Some(id)).await {
        Ok(report) => report,
        Err(e) => {
            return format!(
                "Run `{short}` is interrupted, and its state cannot be read. Continue it in about \
                 a minute with {resume}.\n\n{}",
                render::error(&e)
            );
        }
    };
    match report.status {
        // Nobody took it over: this process could not store its state.
        DisplayStatus::Running | DisplayStatus::Interrupted
            if owner.is_none() || report.run.owner == owner =>
        {
            format!(
                "Run `{short}` is interrupted: its state could not be stored. Continue it in \
                 about a minute with {resume}.\n"
            )
        }
        DisplayStatus::Interrupted => format!(
            "Another process continued run `{short}` and has stopped. Continue it with {resume}.\n"
        ),
        status @ (DisplayStatus::Running
        | DisplayStatus::Waiting
        | DisplayStatus::Completed
        | DisplayStatus::Failed
        | DisplayStatus::Cancelled) => format!(
            "Another process continued run `{short}`, which is now {}. See `{COMMAND} status \
             {short}`.\n",
            status.as_str()
        ),
    }
}
