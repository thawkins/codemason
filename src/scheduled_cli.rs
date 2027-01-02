//! `cdmn scheduled`: lists the scheduled jobs of the app and of the config,
//! shows their runs, and runs one to its end.
//!
//! It shows the columns of `/scheduled`, from
//! [`codemason_app_core::scheduled_tables`]. Jobs are added and changed in the
//! app only. The engine of this process is never started, so no command here
//! starts a job because it is due.
//!
//! Lists and replies go to stdout; every refusal and failure goes to stderr.
//!
//! Depends on `codemason-agent` (the job engine) and `codemason-app-core` (the
//! columns, and the handler of research updates).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use chrono::Utc;
use codemason_agent::scheduled::{
    ConfigSource, FinishedRun, JobEngine, StartError, damaged_job_warning, run_state,
};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::WaitingStep;
use codemason_app_core::app::quit::MCP_SHUTDOWN_TIMEOUT;
use codemason_app_core::app::research_job::ResearchUpdates;
use codemason_app_core::scheduled_tables::{
    JOB_COLUMNS, LOG_SHOWN, RUN_COLUMNS, empty_log, job_cells, run_cells,
};
use codemason_config::ScheduledConfig;
use codemason_types::sanitize_terminal::sanitize_terminal;
use codemason_types::strutil::short_prefix;
use codemason_types::{RunOutcome, RunStanding, ScheduledRun, WaitKind};

use crate::cli::CliExit;
use crate::cli_out::{cliprint, cliprint_err, cliprintln, cliprintln_err};

const EMPTY_LIST: &str = "No scheduled jobs. Add one in the app with `/scheduled add`. Jobs with \
                          webhooks or notifications are set up in the config.";

const USAGE: &str = "\
cdmn scheduled - jobs that run an agent or a workflow on a schedule

Usage:
  cdmn scheduled list        Show all jobs, of the app and of the config
  cdmn scheduled run <id>    Run a job now and print its reply
  cdmn scheduled log [id]    Show the newest runs, of all jobs or of one
  cdmn scheduled help        Show this help

When a job of the app and one of the config have the same id, name them
app:<id> and config:<id>.

`run` exits with 0 on success, 1 when the run failed or could not start, 2 when
the id is missing, unknown or shared, and 3 when its workflow waits for an
approval. It then prints the command that answers it.

Add and change jobs in the app, with /scheduled. Jobs with webhooks or
notifications are set up in the `scheduled` block of the config.
";

/// Runs `cdmn scheduled <args>`.
///
/// `scheduled` is the block of the configuration `main` loaded (from
/// `--config <file>` when given), never reloaded from disk. A config job
/// without a folder of its own runs in `working_dir`.
///
/// # Errors
///
/// Returns a [`CliExit`], after telling why on stderr: 2 for a malformed
/// command and for a name that does not lead to one job, 1 for a run that did
/// not succeed or could not start, 3 for a workflow that waits for an approval.
/// Returns a storage error when the jobs or
/// their runs cannot be read.
pub async fn run_cli(
    args: &[String],
    processor: Arc<SessionProcessor>,
    scheduled: ScheduledConfig,
    working_dir: PathBuf,
) -> Result<()> {
    let typed = args.join(" ");
    let typed = typed.trim();
    let (sub, name) = typed.split_once(char::is_whitespace).unwrap_or((typed, ""));
    let (sub, name) = (sub.to_lowercase(), name.trim());
    let engine = JobEngine::new(
        Arc::clone(&processor),
        ConfigSource::Fixed(scheduled),
        working_dir.clone(),
    );
    match sub.as_str() {
        "" | "list" => list(&engine).await,
        "log" => log(&engine, Some(name).filter(|name| !name.is_empty())).await,
        "run" if name.is_empty() => {
            cliprintln_err!("cdmn scheduled run: missing job id");
            Err(CliExit::usage().into())
        }
        "run" => {
            // As the app and `cdmn serve` do, or research updates are refused.
            engine.register(Arc::new(ResearchUpdates::new(Arc::clone(&processor))));
            let done = run(&engine, &processor, name, &working_dir).await;
            // The MCP servers of this process would outlive it.
            if tokio::time::timeout(MCP_SHUTDOWN_TIMEOUT, processor.shutdown_mcp())
                .await
                .is_err()
            {
                tracing::warn!("MCP servers did not stop in time; exiting anyway");
            }
            Ok(done?)
        }
        "help" | "--help" | "-h" => {
            cliprint!("{USAGE}");
            Ok(())
        }
        _ => {
            let sub = one_line(&sub);
            cliprintln_err!("cdmn scheduled: unknown sub-command `{sub}`\n");
            cliprint_err!("{USAGE}");
            Err(CliExit::usage().into())
        }
    }
}

/// Prints every job of both sources, and on stderr those that cannot be read.
async fn list(engine: &Arc<JobEngine>) -> Result<()> {
    let jobs = engine.jobs().await?;
    let damaged = engine.damaged_jobs().await?;
    for job in &damaged {
        cliprintln_err!("[warn] {}", one_line(&damaged_job_warning(job)));
    }
    if jobs.is_empty() && !damaged.is_empty() {
        return Ok(());
    }
    if jobs.is_empty() {
        cliprintln!("{EMPTY_LIST}");
        return Ok(());
    }
    let now = Utc::now();
    let rows: Vec<_> = jobs.iter().map(|job| job_cells(job, now)).collect();
    cliprint!("{}", columns(JOB_COLUMNS, &rows));
    Ok(())
}

/// Prints the newest runs of the job `name`, or without one of all jobs.
async fn log(engine: &Arc<JobEngine>, name: Option<&str>) -> Result<()> {
    let runs = match engine.runs(name, LOG_SHOWN).await {
        Ok(runs) => runs,
        Err(refused) => return Err(tell("log", refused).into()),
    };
    if runs.is_empty() {
        cliprintln!("{}", one_line(&empty_log(name)));
        return Ok(());
    }
    let rows: Vec<_> = runs.iter().map(run_cells).collect();
    cliprint!("{}", columns(RUN_COLUMNS, &rows));
    Ok(())
}

/// Runs the job `name` to its end and prints its reply, or on stderr why it did
/// not succeed. When its workflow waits for a person, prints how to answer.
async fn run(
    engine: &Arc<JobEngine>,
    processor: &SessionProcessor,
    name: &str,
    folder: &Path,
) -> Result<(), CliExit> {
    let finished = engine
        .run_by_name_to_end(name, folder)
        .await
        .map_err(|refused| tell("run", refused))?;
    if matches!(
        finished.run.standing,
        Some(RunStanding::Waiting | RunStanding::WaitingForAnswer)
    ) {
        let told = waiting(
            &finished.run,
            &waiting_steps(processor, &finished.run).await,
        );
        cliprint!("{}", sanitize_terminal(&told));
        return Err(CliExit::waiting());
    }
    match answer(finished, name) {
        Ok(text) => {
            cliprintln!("{}", sanitize_terminal(&text));
            Ok(())
        }
        Err(reason) => {
            cliprintln_err!("cdmn scheduled run: {}", sanitize_terminal(&reason));
            Err(CliExit::failure())
        }
    }
}

/// The steps of the workflow run of `run` that wait for a person.
async fn waiting_steps(processor: &SessionProcessor, run: &ScheduledRun) -> Vec<WaitingStep> {
    let approvals = processor
        .storage_op(|storage| storage.waiting_job_approvals())
        .await;
    let approvals = approvals.unwrap_or_else(|e| {
        // The run is what counts; its status names the steps too.
        tracing::warn!(error = %e, "the waiting approvals could not be read");
        Vec::new()
    });
    let of_run = approvals
        .into_iter()
        .filter(|approval| Some(&approval.workflow_run) == run.workflow_run_id.as_ref());
    of_run.map(|approval| approval.step).collect()
}

/// What to print for `run`, in which `steps` wait. Without their texts, which can
/// quote what an agent wrote.
fn waiting(run: &ScheduledRun, steps: &[WaitingStep]) -> String {
    let id = short_prefix(run.workflow_run_id.as_deref().unwrap_or_default(), 8);
    let mut text = format!(
        "Job `{}`, workflow `{}`, run {id}: {}.\n",
        run.job_id,
        run.workflow.as_deref().unwrap_or_default(),
        run_state(run),
    );
    let of_kind = |kind| -> Vec<&str> {
        let steps = steps.iter().filter(|step| step.kind == kind);
        steps.map(|step| step.step.as_str()).collect()
    };
    let forms = of_kind(WaitKind::Answer);
    // Only several need to be told apart.
    let commands = |verb: &str, ids: &[&str]| match ids {
        _ if steps.len() < 2 => format!("  cdmn workflow {verb} {id}\n"),
        ids => ids
            .iter()
            .map(|step| format!("  cdmn workflow {verb} {id} {step}\n"))
            .collect(),
    };
    // Without any step they could not be read.
    if forms.len() < steps.len() || steps.is_empty() {
        let approve = commands("approve", &of_kind(WaitKind::Approval));
        text.push_str(&format!("To approve, in {}:\n{approve}", run.directory));
        text.push_str("To reject, type `reject` in place of `approve`.\n");
    }
    if !forms.is_empty() {
        let answer = commands("answer", &forms);
        text.push_str(&format!("To answer, in {}:\n{answer}", run.directory));
        text.push_str("To decline, type `decline` in place of `answer`.\n");
    }
    text
}

/// What to print for a run of the job `name`: when it succeeded its reply, or
/// for work that has none what is recorded of it; else why it did not succeed.
fn answer(finished: FinishedRun, name: &str) -> Result<String, String> {
    let FinishedRun { run, reply } = finished;
    let outcome = match run.outcome {
        Some(RunOutcome::Success) => {
            return Ok(reply.or(run.detail).unwrap_or_else(|| "Done.".to_string()));
        }
        Some(outcome @ (RunOutcome::Error | RunOutcome::Cancelled | RunOutcome::Skipped)) => {
            outcome.as_str()
        }
        None => "unfinished",
    };
    let reason = run.detail.as_deref().unwrap_or("no reason given");
    Err(format!(
        "run {} of `{name}` ended as {outcome}: {reason}",
        run.id
    ))
}

/// Tells on stderr why the sub-command `sub` was refused, and returns the exit
/// code for it.
fn tell(sub: &str, refused: StartError) -> CliExit {
    let (reason, exit) = match refused {
        e @ (StartError::Name(_) | StartError::UnknownJob(_)) => (e.to_string(), CliExit::usage()),
        e @ (StartError::Disabled
        | StartError::AlreadyRunning(_)
        | StartError::WaitsForApproval(_)
        | StartError::WaitsForAnswer(_)
        | StartError::Refused(_)) => (e.to_string(), CliExit::failure()),
        StartError::Storage(e) => (format!("{e:#}"), CliExit::failure()),
    };
    cliprintln_err!("cdmn scheduled {sub}: {}", sanitize_terminal(&reason));
    exit
}

/// `rows` under `headers` in aligned columns, one line each.
fn columns<const N: usize>(headers: [&str; N], rows: &[[String; N]]) -> String {
    let mut lines = vec![headers.map(str::to_string)];
    lines.extend(
        rows.iter()
            .map(|row| row.each_ref().map(|cell| one_line(cell))),
    );
    let mut widths = [0; N];
    for line in &lines {
        for (width, cell) in widths.iter_mut().zip(line) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut text = String::new();
    for line in &lines {
        let cells = line.iter().zip(widths);
        let padded: Vec<_> = cells
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        text.push_str(padded.join("  ").trim_end());
        text.push('\n');
    }
    text
}

/// `text` without control characters and line breaks.
fn one_line(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    sanitize_terminal(&words.join(" ")).into_owned()
}

#[cfg(test)]
#[path = "../tests/inline/scheduled_cli_tests.rs"]
mod tests;
