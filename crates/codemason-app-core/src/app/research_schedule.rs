//! Scheduled research updates with change alerts (`/research schedule`).
//!
//! A research schedule is an ordinary cron event (the `cron_events` table, the
//! scheduler in [`crate::app::cron`], the Cron dialog), so the schedule
//! grammar, pausing, Run now and logging all come from the cron system. What
//! marks it as research is the reserved agent name [`RESEARCH_CRON_AGENT`]:
//! the event's prompt is the command it runs, `/research update <name>`,
//! optionally followed by [`NOTIFY_ALWAYS_FLAG`]. Using the existing columns
//! means no database migration.
//!
//! When such an event comes due, the scheduler does not spawn an agent. It
//! runs [`run_scheduled_update`], which replays the item's recorded invocation
//! the way `/research update` and `PUT /research/{name}` do, then compares the
//! report before and after with the diff deck's parser
//! ([`codemason_research::parse_report`] and
//! [`codemason_research::deck::diff_reports`]). Comparing the two texts held in
//! memory, rather than two dated files, also covers a same-day update that
//! rewrote the day's report in place.
//!
//! When findings changed (or `--notify-always` is set), the summary is written
//! to `research/<name>/CHANGES-<date>.md` and a [`ResearchAlert`] is published
//! on the event bus as an `AgentNotice` carrying [`RESEARCH_ALERT_PREFIX`]. The
//! App turns it into `App::research_alert`, which the GUI shows as a
//! snackbar with a **View changes** action.
//!
//! Dependencies: `codemason-research` (manager, replay, deck diff),
//! `codemason-agent` (research session adapter, session processor).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_research::deck::{DeckElement, ItemStatus, diff_reports};
use codemason_research::{ResearchIo, ResearchManager, ResearchName, ResearchRunRequest};
use serde::{Deserialize, Serialize};

/// The agent name that marks a cron event as a research schedule.
pub const RESEARCH_CRON_AGENT: &str = "research";

/// Prompt suffix asking for an alert even when no finding changed.
pub const NOTIFY_ALWAYS_FLAG: &str = "--notify-always";

/// Sentinel prefix of an `AgentNotice` message that carries a
/// [`ResearchAlert`] as JSON.
pub const RESEARCH_ALERT_PREFIX: &str = "\u{1}research-alert:";

/// The cron event id a research item's schedule uses.
///
/// # Arguments
/// * `name` - the research item name.
///
/// # Returns
/// `research-<name>`.
#[must_use]
pub fn research_cron_id(name: &str) -> String {
    format!("research-{name}")
}

/// The cron prompt of a research schedule.
///
/// # Arguments
/// * `name` - the research item name.
/// * `notify_always` - alert after every run, not only when findings change.
///
/// # Returns
/// `/research update <name>`, with [`NOTIFY_ALWAYS_FLAG`] when asked for.
#[must_use]
pub fn research_cron_prompt(name: &str, notify_always: bool) -> String {
    if notify_always {
        format!("/research update {name} {NOTIFY_ALWAYS_FLAG}")
    } else {
        format!("/research update {name}")
    }
}

/// Read the item name and notify flag back out of a research schedule's
/// prompt.
///
/// # Returns
/// `(name, notify_always)`, or `None` when the prompt is not a
/// [`research_cron_prompt`].
#[must_use]
pub fn parse_research_cron_prompt(prompt: &str) -> Option<(String, bool)> {
    let mut words = prompt.split_whitespace();
    if words.next()? != "/research" || words.next()? != "update" {
        return None;
    }
    let name = words.next()?.to_string();
    let mut notify_always = false;
    for word in words {
        if word == NOTIFY_ALWAYS_FLAG {
            notify_always = true;
        } else {
            return None;
        }
    }
    ResearchName::try_new(&name).ok()?;
    Some((name, notify_always))
}

/// The cadences the Schedule dialog offers, as `(label, cron schedule)`.
pub const CADENCES: [(&str, &str); 3] = [
    ("Daily", "every 1d"),
    ("Weekly", "every 7d"),
    ("Monthly", "every 30d"),
];

/// Turn a cadence word (`daily`, `weekly`, `monthly`) into its cron schedule;
/// any other text is taken as a cron schedule expression as it is.
///
/// # Arguments
/// * `cadence` - the word or expression.
///
/// # Returns
/// The schedule expression for `cron_add`.
#[must_use]
pub fn schedule_for(cadence: &str) -> String {
    let trimmed = cadence.trim();
    CADENCES
        .iter()
        .find(|(label, _)| label.eq_ignore_ascii_case(trimmed))
        .map_or_else(|| trimmed.to_string(), |(_, expr)| (*expr).to_string())
}

/// When the custom schedule `expr` would first run, for the Schedule form's
/// live preview: the same parser `cron_add` uses, so a schedule the preview
/// accepts is one the scheduler takes.
///
/// # Arguments
/// * `expr` - a schedule expression (`every 12h`, `from <ISO-8601> every 7d`).
///
/// # Returns
/// `"Next run: <local time>"`.
///
/// # Errors
/// Why `expr` is not a schedule.
pub fn schedule_preview(expr: &str) -> Result<String, String> {
    let parsed = codemason_types::parse_schedule(expr.trim(), chrono::Utc::now())
        .map_err(|e| e.to_string())?;
    let local = parsed.next_due.with_timezone(&chrono::Local);
    Ok(format!("Next run: {}", local.format("%Y-%m-%d %H:%M")))
}

/// What a scheduled update found, published to the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchAlert {
    /// The research item name.
    pub name: String,
    /// New, added or updated items across the report's sections.
    pub changed: usize,
    /// The written change summary, when there was one to write.
    pub changes_path: Option<PathBuf>,
}

impl ResearchAlert {
    /// The line the snackbar and the log show.
    #[must_use]
    pub fn message(&self) -> String {
        match self.changed {
            0 => format!("Scheduled update of {}: no findings changed", self.name),
            1 => format!("Scheduled update of {}: 1 item changed", self.name),
            n => format!("Scheduled update of {}: {n} items changed", self.name),
        }
    }

    /// Encode the alert as an `AgentNotice` message.
    #[must_use]
    pub fn to_notice(&self) -> String {
        format!(
            "{RESEARCH_ALERT_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    /// Decode an `AgentNotice` message written by [`Self::to_notice`].
    #[must_use]
    pub fn from_notice(message: &str) -> Option<Self> {
        serde_json::from_str(message.strip_prefix(RESEARCH_ALERT_PREFIX)?).ok()
    }
}

/// The changes between two versions of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchChanges {
    /// New, added or updated items across every section.
    pub changed: usize,
    /// A markdown summary listing them by section.
    pub markdown: String,
}

/// Compare two versions of a report's text.
///
/// An older text that cannot be parsed (an item's first report, or one that
/// predates the sections the deck reads) counts every item of the newer one
/// as new.
///
/// # Arguments
/// * `name` - the item name, for the summary heading.
/// * `older` - the report before the run.
/// * `newer` - the report after it.
///
/// # Returns
/// The change count and summary.
#[must_use]
pub fn diff_findings(name: &str, older: &str, newer: &str) -> ResearchChanges {
    let Ok(newer) = codemason_research::parse_report(newer) else {
        return ResearchChanges {
            changed: 0,
            markdown: format!("# Changes in {name}\n\nThe new report could not be read.\n"),
        };
    };
    let older = codemason_research::parse_report(older).unwrap_or_default();
    let diff = diff_reports(&older, &newer);
    let mut markdown = format!("# Changes in {name}\n");
    let mut changed = 0;
    for element in &diff.elements {
        let entries: Vec<_> = element
            .items
            .iter()
            .filter(|entry| entry.status.is_change())
            .collect();
        if entries.is_empty() {
            continue;
        }
        changed += entries.len();
        let heading = element.element.map_or("Other", DeckElement::label);
        markdown.push_str(&format!("\n## {heading}\n\n"));
        for entry in entries {
            let tag = match entry.status {
                ItemStatus::New | ItemStatus::Added => "new",
                ItemStatus::Update => "updated",
                ItemStatus::Old => "unchanged",
            };
            markdown.push_str(&format!("- **{tag}**: {}\n", entry.bullet));
        }
    }
    if changed == 0 {
        markdown.push_str("\nNo findings changed.\n");
    }
    ResearchChanges { changed, markdown }
}

/// What a scheduled update needs from the session processor, cloned out of it
/// so the run can go on in its own task after the scheduler tick returns.
#[derive(Clone)]
pub struct ScheduleDeps {
    tool_registry: Arc<codemason_agent::tool::ToolRegistry>,
    provider_registry: Arc<codemason_agent::provider::ProviderRegistry>,
    event_bus: Arc<codemason_agent::event::EventBus>,
    storage: Arc<codemason_storage::Storage>,
    config: Arc<codemason_config::Config>,
}

impl std::fmt::Debug for ScheduleDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScheduleDeps").finish_non_exhaustive()
    }
}

impl ScheduleDeps {
    /// Clone the parts of `processor` a research run uses.
    ///
    /// # Arguments
    /// * `processor` - the shared session processor.
    /// * `working_dir` - the project root, whose configuration applies.
    #[must_use]
    pub fn from_processor(
        processor: &codemason_agent::session::processor::SessionProcessor,
        working_dir: &Path,
    ) -> Self {
        Self {
            tool_registry: processor.tool_registry.clone(),
            provider_registry: processor.provider_registry.clone(),
            event_bus: processor.event_bus.clone(),
            storage: processor.session_manager.storage().clone(),
            config: processor.load_config_for(working_dir),
        }
    }

    /// Publish `alert` for the App to show.
    pub fn publish(&self, alert: &ResearchAlert) {
        self.event_bus
            .publish(codemason_types::event::Event::AgentNotice {
                session_id: String::new(),
                message: alert.to_notice(),
            });
    }
}

/// Run a scheduled update of `name` and report what changed.
///
/// Replays the item's recorded invocation (as `/research update` does), with
/// the clarifying question off because nobody is there to answer it.
///
/// # Arguments
/// * `deps` - tools, providers, event bus, storage and configuration.
/// * `working_dir` - the project root; the research root is `<root>/research`.
/// * `name` - the research item name.
/// * `notify_always` - write the summary and alert even with no change.
///
/// # Returns
/// The alert to publish, or `None` when nothing changed and
/// `notify_always` is off.
///
/// # Errors
/// A message when the item is missing, has no recorded invocation, or the run
/// fails.
pub async fn run_scheduled_update(
    deps: &ScheduleDeps,
    working_dir: &Path,
    name: &str,
    notify_always: bool,
) -> Result<Option<ResearchAlert>, String> {
    let root = working_dir.join("research");
    let manager = ResearchManager::new(&root);
    let item = manager.show(name).await.map_err(|e| e.to_string())?;
    let recorded = item
        .invocation
        .clone()
        .ok_or_else(|| format!("research/{name} has no recorded command to replay"))?;
    let mut request = ResearchRunRequest::from_invocation(&recorded).map_err(|e| e.to_string())?;
    request.name = name.to_string();
    request.title = Some(item.title.clone());
    request.clarify = Some(false);
    codemason_research::collection::apply_current(&root, item.collection.as_deref(), &mut request);
    // Nobody is there to approve a plan on a schedule.
    request.review_plan = false;

    let before = newest_report(&root, name).await.unwrap_or_default();
    let cfg = deps.config.clone();
    let config = codemason_research::build_session_config(&request, Some(&cfg));
    let active_model = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &deps.provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone());
    let session = codemason_agent::research_adapter::build_research_session(
        &deps.tool_registry,
        manager.clone(),
        name.to_string(),
        working_dir.to_path_buf(),
        deps.event_bus.clone(),
        Some(deps.storage.clone()),
        Some(cfg.clone()),
        Some(deps.provider_registry.clone()),
        active_model,
        Some(name),
        config.web.max_queries,
    );
    session
        .run(
            name,
            &item.title,
            &config,
            Arc::new(codemason_research::session::NoopObserver),
        )
        .await
        .map_err(|e| e.to_string())?;

    let after = newest_report(&root, name).await?;
    let changes = diff_findings(name, &before, &after);
    if changes.changed == 0 && !notify_always {
        return Ok(None);
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d").to_string();
    let research_name = ResearchName::try_new(name).map_err(|e| e.to_string())?;
    let path = ResearchIo::item_dir(&root, &research_name).join(format!("CHANGES-{stamp}.md"));
    ResearchIo::atomic_write(&path, &changes.markdown)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(ResearchAlert {
        name: name.to_string(),
        changed: changes.changed,
        changes_path: Some(path),
    }))
}

/// The newest report's text.
async fn newest_report(root: &Path, name: &str) -> Result<String, String> {
    let name = ResearchName::try_new(name).map_err(|e| e.to_string())?;
    let path = ResearchIo::find_research_md(root, &name)
        .await
        .map_err(|e| e.to_string())?;
    ResearchIo::read_file(&path)
        .await
        .map_err(|e| e.to_string())
}

impl crate::app::App {
    /// Schedule `name` to be re-run, as `/research schedule` does.
    ///
    /// The schedule is a cron event named [`research_cron_id`] owned by
    /// [`RESEARCH_CRON_AGENT`]; an existing schedule of the item is replaced.
    ///
    /// # Arguments
    /// * `name` - the research item name.
    /// * `cadence` - `daily`, `weekly`, `monthly` or a cron schedule.
    /// * `notify_always` - alert after every run, not only on change.
    ///
    /// # Returns
    /// A line naming the schedule and its first run.
    ///
    /// # Errors
    /// A message when the item does not exist, has no recorded command to
    /// replay, or the schedule is not valid.
    pub fn research_schedule(
        &mut self,
        name: &str,
        cadence: &str,
        notify_always: bool,
    ) -> Result<String, String> {
        let research_name = ResearchName::try_new(name).map_err(|e| e.to_string())?;
        let dir = ResearchIo::item_dir(&self.cwd_path.join("research"), &research_name);
        if !dir.is_dir() {
            return Err(format!("No research item is named `{name}`."));
        }
        // Check the new cadence before removing the old schedule: a bad one
        // must leave the item scheduled as it was.
        let schedule = schedule_for(cadence);
        schedule_preview(&schedule).map_err(|e| format!("`{schedule}` is not a schedule: {e}"))?;
        let id = research_cron_id(name);
        if matches!(self.storage.get_cron_event(&id), Ok(Some(_))) {
            self.cron_delete(&id)?;
        }
        let line = self.cron_add(
            &id,
            RESEARCH_CRON_AGENT,
            &schedule,
            &research_cron_prompt(name, notify_always),
            true,
        )?;
        self.status = format!("research: scheduled '{name}'");
        Ok(line)
    }

    /// Remove `name`'s schedule, as `/research unschedule` does.
    ///
    /// # Errors
    /// A message when the item has no schedule or the delete fails.
    pub fn research_unschedule(&mut self, name: &str) -> Result<String, String> {
        let line = self.cron_delete(&research_cron_id(name))?;
        self.status = format!("research: unscheduled '{name}'");
        Ok(line)
    }

    /// Every research schedule, by item name, for the List dialog's
    /// **Next update** column.
    ///
    /// # Returns
    /// `(name, due summary)` for each research cron event, the summary as the
    /// Cron dialog words it (`next 2026-01-02 10:00 +01:00 (in 5h)`).
    #[must_use]
    pub fn research_schedules(&self) -> Vec<(String, String)> {
        let now = chrono::Utc::now();
        let zone = *chrono::Local::now().offset();
        self.storage
            .list_cron_events()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.agent_type == RESEARCH_CRON_AGENT)
            .filter_map(|row| {
                let (name, _) = parse_research_cron_prompt(&row.prompt)?;
                Some((name, crate::cron_panel::due_summary(&row, now, zone)))
            })
            .collect()
    }
}
