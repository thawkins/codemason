//! The `/drift` slash command (spec `driftwatch` FR-011 to FR-013, FR-021 to
//! FR-023): turn the drift watcher on and off, show its checks, label the
//! latest one and export the labelled ones.
//!
//! A child of the slash-command dispatcher (`app/slash.rs`), which calls
//! [`App::handle_drift_command`]. Config, storage and file work runs on a
//! blocking thread.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use codemason_agent::drift::{
    DriftStop, expected_for, loaded_model, resume_all, stop_all, stop_in_effect,
};
use codemason_config::drift_watch::{DriftWatchConfig, DriftWatchMode, persist_mode};
use codemason_storage::{DriftCheckRow, Storage};
use codemason_types::guard::open_new_owner_only;
use codemason_types::strutil::truncate_chars;
use codemason_types::url_validation::loopback_base_url;

use crate::app::mdtable;
use crate::app::state::App;
use crate::text_utils::pluralize;

/// The six labels with what each one means, in the order they are listed.
const LABELS: [(&str, &str); 6] = [
    ("ok", "on the request and moving forward"),
    (
        "exploring",
        "on the request, reading to learn what it needs",
    ),
    ("repeating", "doing nearly the same thing again"),
    ("stuck", "hitting errors it is not resolving"),
    (
        "scope",
        "on the request, but also changing things not asked for",
    ),
    ("offtask", "not working on the request"),
];
/// How many checks `/drift` lists.
const SHOWN_CHECKS: usize = 5;
/// Most characters of an error or a server's model name in a reply.
const MAX_SHOWN_CHARS: usize = 300;
/// What `drift_watch.base_url` must be. The address itself is not repeated when
/// it is refused: it may hold a password.
const ADDRESS_RULE: &str = "`drift_watch.base_url` must be a loopback address without a user \
     name or password, such as http://127.0.0.1:8000";

/// A reply's text, and the status line that goes with it.
type Reply = (String, &'static str);

/// Runs blocking work off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .context("the background task failed")?
}

/// The text on one line and cut to a readable length.
fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&text, MAX_SHOWN_CHARS)
}

/// The score to two decimals.
fn score(row: &DriftCheckRow) -> String {
    row.check
        .drift_score
        .map_or_else(|| "-".to_string(), |score| format!("{score:.2}"))
}

/// The labels as a Markdown list.
fn label_list() -> String {
    LABELS
        .iter()
        .map(|(label, meaning)| format!("- `{label}` - {meaning}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn help() -> Reply {
    let text = format!(
        "## /drift - drift watcher\n\n\
         Asks a local Laya server every few tool steps whether the agent is on track, and \
         stores the answers. It changes nothing the agent does.\n\n\
         | Command | Description |\n\
         |---|---|\n\
         | `/drift` | Show the settings, the counts and the last five checks |\n\
         | `/drift on` | Turn the watcher on |\n\
         | `/drift off` | Turn the watcher off at once, and keep the stored checks |\n\
         | `/drift label <value>` | Label this session's latest successful check |\n\
         | `/drift export <path>` | Write all labelled checks to a new file |\n\
         | `/drift help` | Show this help |\n\n\
         The labels are:\n\n{}",
        label_list()
    );
    (text, "drift: help")
}

/// Labels the session's newest successful check and returns it, or `None` when
/// there is none.
fn label_latest(storage: &Storage, session_id: &str, label: &str) -> Result<Option<DriftCheckRow>> {
    if !storage.label_latest_drift_check(session_id, label)? {
        return Ok(None);
    }
    // A check that arrived since then has no label, so it is not taken for the
    // one just labelled. Any number of failed checks may be newer, so read all.
    let rows = storage.recent_drift_checks(session_id, usize::MAX)?;
    Ok(rows
        .into_iter()
        .find(|row| row.check.error.is_none() && row.label.as_deref() == Some(label)))
}

/// Writes every labelled check to a new file, one JSON object per line, and
/// returns how many. Creates no file when there are none.
fn export_labelled(storage: &Storage, path: &Path) -> Result<usize> {
    let rows = storage.labelled_drift_checks()?;
    if rows.is_empty() {
        return Ok(0);
    }
    // Build all lines first, so that a bad row leaves no file behind.
    let mut lines = String::new();
    for row in &rows {
        let label = row.label.as_deref().unwrap_or_default();
        let expected = expected_for(label)
            .with_context(|| format!("check {} has the unknown label `{label}`", row.id))?;
        let questions: serde_json::Value = serde_json::from_str(&row.check.questions)
            .with_context(|| format!("the questions of check {} are not valid JSON", row.id))?;
        let line = serde_json::json!({
            "state": row.check.state,
            "questions": questions,
            "expected": expected,
        });
        lines.push_str(&line.to_string());
        lines.push('\n');
    }
    let mut file = open_new_owner_only(path).map_err(|e| {
        let already_exists = e.kind() == std::io::ErrorKind::AlreadyExists;
        anyhow::Error::new(e).context(if already_exists {
            format!("`{}` already exists and was not changed", path.display())
        } else {
            format!("could not create `{}`", path.display())
        })
    })?;
    file.write_all(lines.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| {
            format!(
                "writing stopped part way, so `{}` is incomplete",
                path.display()
            )
        })?;
    Ok(rows.len())
}

impl App {
    /// Handle the `/drift` command (spec `driftwatch`).
    ///
    /// # Arguments
    ///
    /// * `args` - empty for the status, or `on`, `off`, `label <value>`,
    ///   `export <path>` or `help`.
    pub(super) async fn handle_drift_command(&mut self, args: &str) {
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(sub, rest)| (sub, rest.trim()));
        let (text, status) = match sub.to_lowercase().as_str() {
            "" => self.drift_status().await,
            "on" => self.drift_on().await,
            "off" => self.drift_off().await,
            "label" => self.drift_label(rest).await,
            "export" => self.drift_export(rest).await,
            "help" | "--help" | "-h" => help(),
            other => (
                format!("Unknown subcommand `{other}`. Usage: `/drift [on|off|label|export|help]`"),
                "drift: usage",
            ),
        };
        // `/drift off` also runs during a turn, so the answer being streamed must
        // not run into the reply.
        self.on_report_block(&format!("From: /drift\n\n{text}"));
        self.status = status.to_string();
    }

    /// The `drift_watch` section the session's next turn will use.
    async fn drift_config(&mut self) -> Result<DriftWatchConfig> {
        let processor = Arc::clone(&self.session_processor);
        let directory = self.branch_directory();
        blocking(move || {
            let config = processor.load_config_for(&directory);
            Ok(config.drift_watch.clone().unwrap_or_default())
        })
        .await
    }

    /// `/drift on` (FR-021): save the mode, clear any stop, ask the server.
    async fn drift_on(&mut self) -> Reply {
        let path = match blocking(|| persist_mode(DriftWatchMode::Log)).await {
            Ok(path) => path,
            Err(e) => {
                return (
                    format!(
                        "[err] The drift watcher is not on: the setting could not be saved. {e:#}"
                    ),
                    "drift: error",
                );
            }
        };
        self.session_processor.invalidate_config_cache();
        resume_all();
        let config = match self.drift_config().await {
            Ok(config) => config,
            Err(e) => {
                return (
                    format!("[err] The setting is saved, but could not be read back. {e:#}"),
                    "drift: error",
                );
            }
        };
        if config.mode == DriftWatchMode::Off {
            return (
                format!(
                    "[warn] `log` is saved in `{}`, but something else sets the mode to `off`, \
                     so the drift watcher stays off. Check the environment variables \
                     CODEMASON_CONFIG and CODEMASON_CONFIG_CONTENT.",
                    path.display()
                ),
                "drift: off",
            );
        }
        let Some(address) = loopback_base_url(&config.base_url) else {
            return (
                format!(
                    "[warn] The setting is saved, but no check can run: {ADDRESS_RULE}. Change \
                     it in `{}`, then run `/drift on` again.",
                    path.display()
                ),
                "drift: bad address",
            );
        };
        let wanted = &config.model;
        let text = match loaded_model(&address).await {
            Ok(loaded) if loaded == *wanted => format!(
                "The drift watcher is on, from the next turn. Laya answered at {address} and \
                 has `{wanted}` loaded."
            ),
            Ok(loaded) => format!(
                "The drift watcher is on, from the next turn.\n\n\
                 [warn] Laya at {address} has `{}` loaded, but `drift_watch.model` is \
                 `{wanted}`. Load that model, or change the setting.",
                one_line(&loaded)
            ),
            Err(e) => format!(
                "The drift watcher is on, from the next turn.\n\n\
                 [warn] Laya is not answering at {address}: {}\n\n\
                 Start it with `systemctl --user start laya`. If it has just started, it may \
                 still be loading its model.",
                one_line(&format!("{e:#}"))
            ),
        };
        (text, "drift: on")
    }

    /// `/drift off` (FR-022): stop every session first, then save the mode.
    async fn drift_off(&mut self) -> Reply {
        stop_all();
        let path = match blocking(|| persist_mode(DriftWatchMode::Off)).await {
            Ok(path) => path,
            Err(e) => {
                return (
                    format!(
                        "[warn] The drift watcher is off only until codemason restarts: the \
                         setting could not be saved. {e:#}"
                    ),
                    "drift: off until restart",
                );
            }
        };
        self.session_processor.invalidate_config_cache();
        match self.drift_config().await {
            Ok(config) if config.mode == DriftWatchMode::Off => (
                "The drift watcher is off. It has stopped at once, also in turns that are \
                 already running. Stored checks and labels are kept."
                    .to_string(),
                "drift: off",
            ),
            Ok(_) => (
                format!(
                    "[warn] The drift watcher is off only until codemason restarts: `off` is \
                     saved in `{}`, but the environment sets the mode to `log`. Check the \
                     environment variables CODEMASON_CONFIG and CODEMASON_CONFIG_CONTENT.",
                    path.display()
                ),
                "drift: off until restart",
            ),
            Err(e) => (
                format!(
                    "[warn] The drift watcher is off and the setting is saved, but it could not \
                     be read back. {e:#}"
                ),
                "drift: off",
            ),
        }
    }

    /// `/drift` (FR-011). Does not contact the server.
    async fn drift_status(&mut self) -> Reply {
        match self.drift_status_text().await {
            Ok(text) => (text, "drift: status"),
            Err(e) => (
                format!("[err] The status could not be read. {e:#}"),
                "drift: error",
            ),
        }
    }

    async fn drift_status_text(&mut self) -> Result<String> {
        let config = self.drift_config().await?;
        let address = loopback_base_url(&config.base_url);
        let session_id = self.session.session_id.clone();
        let stop = stop_in_effect(session_id.as_deref());
        let state = match (config.mode, &address, stop) {
            (DriftWatchMode::Off, _, _) => "off.",
            (DriftWatchMode::Log, None, _) => {
                "on, but no check can run until the address is changed. Then run `/drift on`."
            }
            (DriftWatchMode::Log, Some(_), None) => "on.",
            (DriftWatchMode::Log, Some(_), Some(DriftStop::Process)) => {
                "on in the configuration, but stopped in this process. `/drift on` starts it again."
            }
            (DriftWatchMode::Log, Some(_), Some(DriftStop::Session)) => {
                "on, but stopped for this session after repeated failures or a bad address. \
                 `/drift on` starts it again."
            }
        };
        let storage = Arc::clone(&self.storage);
        let (counts, recent) = blocking(move || {
            let recent = session_id
                .map(|id| storage.recent_drift_checks(&id, SHOWN_CHECKS))
                .transpose()?;
            Ok((storage.drift_check_counts()?, recent))
        })
        .await?;

        let address = address.unwrap_or_else(|| format!("not usable: {ADDRESS_RULE}"));
        let mut text = format!(
            "The drift watcher is {state}\n\n\
             - Address: {address}\n\
             - Model: `{}`\n\
             - Cadence: every {} tool steps\n\
             - All sessions: {} checks, {} failed, {} labelled\n\n",
            config.model, config.every_steps, counts.total, counts.failed, counts.labelled
        );
        match recent {
            None => text.push_str("There is no session open."),
            Some(rows) if rows.is_empty() => text.push_str("This session has no checks yet."),
            Some(rows) => {
                text.push_str("Last checks of this session, newest first:\n\n");
                text.push_str("| Step | Score | Label |\n|---|---|---|\n");
                for row in &rows {
                    let result = match &row.check.error {
                        Some(error) => format!("failed: {}", one_line(error)),
                        None => score(row),
                    };
                    let label = row.label.as_deref().unwrap_or("-");
                    text.push_str(&mdtable::row(&[
                        row.check.step.to_string().as_str(),
                        result.as_str(),
                        label,
                    ]));
                }
            }
        }
        Ok(text)
    }

    /// `/drift label <value>` (FR-012).
    async fn drift_label(&mut self, value: &str) -> Reply {
        let label = value.to_lowercase();
        if expected_for(&label).is_none() {
            let problem = if value.is_empty() {
                "Usage: `/drift label <value>`".to_string()
            } else {
                format!("Unknown label `{value}`, so nothing was labelled")
            };
            return (
                format!("{problem}. The labels are:\n\n{}", label_list()),
                "drift: usage",
            );
        }
        let Some(session_id) = self.session.session_id.clone() else {
            return ("There is no session open.".to_string(), "drift: no session");
        };
        let storage = Arc::clone(&self.storage);
        let chosen = label.clone();
        match blocking(move || label_latest(&storage, &session_id, &chosen)).await {
            Ok(Some(row)) => (
                format!(
                    "Labelled the check at step {} (score {}) as `{label}`.",
                    row.check.step,
                    score(&row)
                ),
                "drift: labelled",
            ),
            Ok(None) => (
                "This session has no successful check to label.".to_string(),
                "drift: nothing to label",
            ),
            Err(e) => (
                format!("[err] The check could not be labelled. {e:#}"),
                "drift: error",
            ),
        }
    }

    /// `/drift export <path>` (FR-013).
    async fn drift_export(&mut self, path: &str) -> Reply {
        if path.is_empty() {
            return ("Usage: `/drift export <path>`".to_string(), "drift: usage");
        }
        let path: PathBuf = self
            .branch_directory()
            .join(Self::expand_home_path(Path::new(path)));
        let storage = Arc::clone(&self.storage);
        let target = path.clone();
        match blocking(move || export_labelled(&storage, &target)).await {
            Ok(0) => (
                "No check has a label yet, so no file was written. Label one with \
                 `/drift label <value>`."
                    .to_string(),
                "drift: nothing to export",
            ),
            Ok(count) => (
                format!(
                    "Wrote {} to `{}`.",
                    pluralize(count, "line", "lines"),
                    path.display()
                ),
                "drift: exported",
            ),
            Err(e) => (format!("[err] Export failed: {e:#}"), "drift: error"),
        }
    }
}
