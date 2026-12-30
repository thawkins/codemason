//! Scheduled research updates with change alerts (`/research schedule`).
//!
//! A research schedule is an ordinary job of the app ([`crate::app::scheduled`],
//! the dialog of scheduled jobs), so the schedule grammar, pausing, Run now and the history
//! all come from there. What marks it as research is the reserved agent name
//! [`RESEARCH_AGENT`]: the job's prompt is the command it runs,
//! `/research update <name>`, optionally followed by [`NOTIFY_ALWAYS_FLAG`].
//! Job ids are unique over all projects, so of two projects with an item of one
//! name only one can schedule it.
//!
//! When such a job comes due, the engine does not start an agent. Its handler,
//! [`crate::app::research_job`], runs [`run_scheduled_update`], which replays the
//! item's recorded invocation the way `/research update` and
//! `PUT /research/{name}` do, then tells what changed ([`BeforeRun`]):
//!
//! - **Report**: the report before and after, with the diff deck's parser
//!   ([`codemason_research::parse_report`] and
//!   [`codemason_research::deck::diff_reports`]).
//! - **Comparison**: the comparison before and after, with
//!   [`codemason_research::recipe::compare::comparison_changes`].
//! - **Tracker**: the run's own newsletter, which has the changes already.
//!
//! What a report or comparison was before is held in memory, because a same-day
//! update rewrites the day's files in place.
//!
//! When something changed (or `--notify-always` is set), the summary is written
//! to `research/<name>/CHANGES-<date>.md`, except for a tracker, and a
//! [`ResearchAlert`] is published on the event bus as an `AgentNotice` carrying
//! [`RESEARCH_ALERT_PREFIX`]. The App turns it into `App::research_alert`,
//! which the GUI shows as a snackbar with a **View changes** action.
//!
//! Dependencies: `codemason-research` (manager, replay, deck diff),
//! `codemason-agent` (research session adapter, session processor).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::scheduled::handler::RESEARCH_AGENT;
use codemason_research::deck::{DeckElement, ItemStatus, diff_reports};
use codemason_research::recipe::ResearchKind;
use codemason_research::recipe::compare::{
    Comparison, comparison_changes, load_comparison, newest_comparison,
};
use codemason_research::recipe::track::read_update_counts;
use codemason_research::{
    AgeSpan, AgeUnit, ResearchIo, ResearchItem, ResearchManager, ResearchName, ResearchRunRequest,
    RunCancel,
};
use codemason_types::{JobSource, JobWork};
use serde::{Deserialize, Serialize};

use super::research_menu::{read_frontmatter_block, report_path};
use super::scheduled::same_folder;

/// Prompt suffix asking for an alert even when no finding changed.
pub const NOTIFY_ALWAYS_FLAG: &str = "--notify-always";

/// Sentinel prefix of an `AgentNotice` message that carries a
/// [`ResearchAlert`] as JSON.
pub const RESEARCH_ALERT_PREFIX: &str = "\u{1}research-alert:";

/// The job id a research item's schedule uses.
///
/// # Arguments
/// * `name` - the research item name.
///
/// # Returns
/// `research-<name>`.
#[must_use]
pub fn research_job_id(name: &str) -> String {
    format!("research-{name}")
}

/// The job prompt of a research schedule.
///
/// # Arguments
/// * `name` - the research item name.
/// * `notify_always` - alert after every run, not only when findings change.
///
/// # Returns
/// `/research update <name>`, with [`NOTIFY_ALWAYS_FLAG`] when asked for.
#[must_use]
pub fn research_job_prompt(name: &str, notify_always: bool) -> String {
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
/// [`research_job_prompt`].
#[must_use]
pub fn parse_research_job_prompt(prompt: &str) -> Option<(String, bool)> {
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

/// Names the app job `id` also when a config job has the same id.
fn app_key(id: &str) -> String {
    format!("{}:{id}", JobSource::App)
}

/// The cadences the Schedule dialog offers, as `(label, schedule)`.
pub const CADENCES: [(&str, &str); 3] = [
    ("Daily", "every 1d"),
    ("Weekly", "every 7d"),
    ("Monthly", "every 30d"),
];

/// Turn a cadence word (`daily`, `weekly`, `monthly`) into its schedule;
/// any other text is taken as a schedule expression as it is.
///
/// # Arguments
/// * `cadence` - the word or expression.
///
/// # Returns
/// The schedule expression for `App::scheduled_add`.
#[must_use]
pub fn schedule_for(cadence: &str) -> String {
    let trimmed = cadence.trim();
    CADENCES
        .iter()
        .find(|(label, _)| label.eq_ignore_ascii_case(trimmed))
        .map_or_else(|| trimmed.to_string(), |(_, expr)| (*expr).to_string())
}

/// When the custom schedule `expr` would first run, for the Schedule form's
/// live preview: the same parser `App::scheduled_add` uses, so a schedule the
/// preview accepts is one the scheduler takes.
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

/// The recorded command of a tracker, or `None` for another type.
fn tracker_request(invocation: &str) -> Option<ResearchRunRequest> {
    let request = ResearchRunRequest::from_invocation(invocation).ok()?;
    match request.recipe.kind {
        ResearchKind::Track => Some(request),
        ResearchKind::Report | ResearchKind::Compare => None,
    }
}

/// The name pattern of the file in which a scheduled update tells what changed,
/// for the Schedule form.
///
/// # Arguments
/// * `invocation` - the item's recorded command, when it has one.
#[must_use]
pub fn changes_file(invocation: Option<&str>) -> &'static str {
    match invocation.and_then(tracker_request) {
        Some(_) => "UPDATE-<edition>.md",
        None => "CHANGES-<date>.md",
    }
}

/// A warning when a tracker's `--age` is shorter than the time between its runs,
/// so that some days are never searched.
///
/// # Arguments
/// * `invocation` - the item's recorded command.
/// * `cadence` - a cadence word or a schedule expression, as [`schedule_for`]
///   takes it.
///
/// # Returns
/// The warning, or `None` when every day is searched, the item is no tracker or
/// has no `--age`, or the schedule does not repeat or cannot be read.
#[must_use]
pub fn span_warning(invocation: &str, cadence: &str) -> Option<String> {
    let (span, between) = unsearched(invocation, cadence)?;
    Some(format!(
        "`--age {span}` is shorter than the {} between runs, so the days in between are not \
         searched.",
        interval_text(between)
    ))
}

/// The `--age` of a tracker and the seconds between its runs, when the runs are
/// further apart than what each of them reads.
fn unsearched(invocation: &str, cadence: &str) -> Option<(AgeSpan, u64)> {
    let span = tracker_request(invocation)?.max_age?;
    let parsed =
        codemason_types::parse_schedule(&schedule_for(cadence), chrono::Utc::now()).ok()?;
    let between = u64::try_from(parsed.schedule.positive_duration_secs()?).ok()?;
    (span.days().saturating_mul(SECS_PER_DAY) < between).then_some((span, between))
}

/// [`span_warning`] in the words of the Schedule form, such as `This runs monthly
/// but reads only the last 7 days.`
///
/// # Arguments
/// * `invocation` - the item's recorded command.
/// * `cadence` - a cadence word or a schedule expression, as [`schedule_for`]
///   takes it.
///
/// # Returns
/// `None` when [`span_warning`] has nothing to warn of.
#[must_use]
pub fn form_span_warning(invocation: &str, cadence: &str) -> Option<String> {
    let (span, between) = unsearched(invocation, cadence)?;
    let every = interval_text(between);
    // An interval that has a word is called by it, however it was typed.
    let word = CADENCES.iter().find(|(label, _)| {
        codemason_types::parse_schedule(&schedule_for(label), chrono::Utc::now())
            .ok()
            .and_then(|parsed| parsed.schedule.positive_duration_secs())
            .is_some_and(|secs| u64::try_from(secs) == Ok(between))
    });
    let runs = word.map_or_else(
        || format!("every {every}"),
        |(label, _)| label.to_ascii_lowercase(),
    );
    let unit = match span.unit() {
        AgeUnit::Days => "day",
        AgeUnit::Months => "month",
        AgeUnit::Years => "year",
    };
    let reads = match span.amount() {
        1 => unit.to_string(),
        many => format!("{many} {unit}s"),
    };
    Some(format!("This runs {runs} but reads only the last {reads}."))
}

const SECS_PER_DAY: u64 = 24 * 60 * 60;

/// `"30 days"`, `"36 hours"`: `secs` in the largest unit that fits it exactly.
fn interval_text(secs: u64) -> String {
    let units = [(SECS_PER_DAY, "day"), (60 * 60, "hour"), (60, "minute")];
    let (count, unit) = units
        .into_iter()
        .find(|(size, _)| secs.is_multiple_of(*size))
        .map_or((secs, "second"), |(size, unit)| (secs / size, unit));
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// What a scheduled update found, published to the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchAlert {
    /// The research item name.
    pub name: String,
    /// New, added or updated items across the report's sections; for a
    /// comparison its changed values, options and ranking; for a tracker the
    /// items added, changed or removed.
    pub changed: usize,
    /// The file that tells what changed: the written summary, or a tracker's
    /// newsletter. For the first run of a tracker, its report.
    pub changes_path: Option<PathBuf>,
    /// What the run found, in its own words, instead of the count of
    /// `changed`. A notice from an older version has none.
    #[serde(default)]
    pub summary: Option<String>,
    /// The folder of the project the item belongs to. An alert of the
    /// scheduler of this app, which works in the open folder, has none.
    #[serde(default)]
    pub directory: Option<PathBuf>,
}

impl ResearchAlert {
    /// The line the snackbar and the log show while the project in `open` is
    /// open. It names the folder of an item of another project.
    #[must_use]
    pub fn message(&self, open: &Path) -> String {
        let found = match (&self.summary, self.changed) {
            (Some(summary), _) => summary.clone(),
            (None, 0) => "no findings changed".to_string(),
            (None, 1) => "1 item changed".to_string(),
            (None, n) => format!("{n} items changed"),
        };
        let line = format!("Scheduled update of {}: {found}", self.name);
        match &self.directory {
            Some(folder) if !self.is_of(open) => format!("{line} (in {})", folder.display()),
            Some(_) | None => line,
        }
    }

    /// Whether the item is one of the project in `open`, so that its changes
    /// can be opened there.
    #[must_use]
    pub fn is_of(&self, open: &Path) -> bool {
        self.directory
            .as_deref()
            .is_none_or(|folder| same_folder(folder, open))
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

/// An item before a scheduled update, to tell afterwards what the run changed.
#[derive(Debug)]
pub struct BeforeRun {
    root: PathBuf,
    name: ResearchName,
    /// `--url-cloak`.
    cloak: bool,
    state: Before,
}

/// What must be known of the time before the run, by research type.
#[derive(Debug)]
enum Before {
    /// The report's text; empty when it could not be read.
    Report(String),
    /// The newest comparison, or `None` for a first run.
    Comparison(Option<Box<Comparison>>),
    /// There is a comparison, but it cannot be read.
    UnreadableComparison,
    /// Nothing: a tracker compares its editions itself.
    Tracker,
}

impl BeforeRun {
    /// Read what the item is before the run.
    ///
    /// # Arguments
    /// * `root` - the `research/` folder.
    /// * `name` - the item.
    /// * `kind` - the type of the run.
    /// * `cloak` - whether the item is written with `--url-cloak`.
    pub async fn read(root: &Path, name: &ResearchName, kind: ResearchKind, cloak: bool) -> Self {
        let state = match kind {
            ResearchKind::Report => {
                Before::Report(newest_report(root, name).await.unwrap_or_default())
            }
            ResearchKind::Compare => {
                let (folder, item) = (root.to_path_buf(), name.clone());
                match blocking(move || newest_comparison(&folder, &item)).await {
                    Ok(comparison) => Before::Comparison(comparison.map(Box::new)),
                    Err(e) => {
                        tracing::warn!(item = %name, error = %e, "the last comparison is unusable");
                        Before::UnreadableComparison
                    }
                }
            }
            ResearchKind::Track => Before::Tracker,
        };
        Self {
            root: root.to_path_buf(),
            name: name.clone(),
            cloak,
            state,
        }
    }

    /// What the finished run changed. Writes `CHANGES-<date>.md` when there is
    /// something to tell, except for a tracker.
    ///
    /// # Arguments
    /// * `file` - the run's [`RunOutcome::recipe_file`].
    /// * `headline` - the run's [`RunOutcome::headline`].
    /// * `notify_always` - alert even with no change.
    ///
    /// # Returns
    /// The alert, or `None` when nothing changed and `notify_always` is off. The
    /// first run of a tracker has nothing to compare with, so it changes
    /// nothing; with `notify_always` its alert says how many items it tracks and
    /// opens the report. When the last comparison cannot be read there is always
    /// an alert, because the changes are not known.
    ///
    /// # Errors
    /// A message when a file of the run cannot be read or the summary cannot be
    /// written.
    ///
    /// [`RunOutcome::recipe_file`]: codemason_research::RunOutcome::recipe_file
    /// [`RunOutcome::headline`]: codemason_research::RunOutcome::headline
    pub async fn alert(
        self,
        file: Option<&Path>,
        headline: Option<&str>,
        notify_always: bool,
    ) -> Result<Option<ResearchAlert>, String> {
        let (changes, summary) = match &self.state {
            Before::Tracker => return self.tracker_alert(file, headline, notify_always).await,
            Before::Report(before) => {
                let after = newest_report(&self.root, &self.name).await?;
                (diff_findings(self.name.as_str(), before, &after), None)
            }
            Before::Comparison(before) => {
                let file = file.ok_or("the run wrote no comparison")?.to_path_buf();
                let after = blocking(move || load_comparison(&file)).await?;
                let changes = comparison_changes(before.as_deref(), &after);
                let changes = ResearchChanges {
                    changed: changes.count(),
                    markdown: changes.markdown(self.name.as_str(), self.cloak),
                };
                (changes, None)
            }
            Before::UnreadableComparison => {
                let summary = "the last comparison could not be read, so what changed is not known";
                let changes = ResearchChanges {
                    changed: 0,
                    markdown: format!(
                        "# Changes in {}\n\nThis is a new comparison: {summary}.\n",
                        self.name
                    ),
                };
                (changes, Some(summary.to_string()))
            }
        };
        if changes.changed == 0 && summary.is_none() && !notify_always {
            return Ok(None);
        }
        let stamp = chrono::Local::now().format("%Y-%m-%d").to_string();
        let path = ResearchIo::item_dir(&self.root, &self.name).join(format!("CHANGES-{stamp}.md"));
        ResearchIo::atomic_write(&path, &changes.markdown)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Some(ResearchAlert {
            name: self.name.to_string(),
            changed: changes.changed,
            changes_path: Some(path),
            summary,
            directory: None,
        }))
    }

    /// The alert of a tracker: the counts of the run's newsletter.
    async fn tracker_alert(
        &self,
        newsletter: Option<&Path>,
        headline: Option<&str>,
        notify_always: bool,
    ) -> Result<Option<ResearchAlert>, String> {
        let (changed, path, summary) = match newsletter {
            Some(path) => {
                let file = path.to_path_buf();
                let counts = blocking(move || {
                    read_update_counts(&file)
                        .ok_or_else(|| format!("{} has no counts", file.display()))
                })
                .await?;
                (counts.news(), path.to_path_buf(), Some(counts.to_string()))
            }
            None => {
                let report = ResearchIo::find_research_md(&self.root, &self.name).await;
                let report = report.map_err(|e| e.to_string())?;
                (0, report, headline.map(str::to_string))
            }
        };
        Ok((changed > 0 || notify_always).then(|| ResearchAlert {
            name: self.name.to_string(),
            changed,
            changes_path: Some(path),
            summary,
            directory: None,
        }))
    }
}

/// Run `read`, which blocks, off the async threads.
async fn blocking<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
    read: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(read).await {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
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
    /// Stops the research run; `None` for a run that nothing stops.
    cancel: Option<RunCancel>,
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
            cancel: None,
        }
    }

    /// Lets `cancel` stop the research run, which then puts its item back as
    /// it was.
    #[must_use]
    pub fn with_cancel(mut self, cancel: RunCancel) -> Self {
        self.cancel = Some(cancel);
        self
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

    let research_name = ResearchName::try_new(name).map_err(|e| e.to_string())?;
    let kind = request.recipe.kind;
    let before = BeforeRun::read(&root, &research_name, kind, request.url_cloak).await;
    let cfg = deps.config.clone();
    let config = codemason_research::build_session_config(&request, Some(&cfg));
    let active_model = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &deps.provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone());
    let mut session = codemason_agent::research_adapter::build_research_session(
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
    if let Some(cancel) = &deps.cancel {
        session = session.with_cancel(cancel.clone());
    }
    let outcome = session
        .run(
            name,
            &item.title,
            &config,
            Arc::new(codemason_research::session::NoopObserver),
        )
        .await
        .map_err(|e| e.to_string())?;

    let (file, headline) = (outcome.recipe_file.as_deref(), outcome.headline.as_deref());
    before.alert(file, headline, notify_always).await
}

/// The newest report's text.
async fn newest_report(root: &Path, name: &ResearchName) -> Result<String, String> {
    let path = ResearchIo::find_research_md(root, name)
        .await
        .map_err(|e| e.to_string())?;
    ResearchIo::read_file(&path)
        .await
        .map_err(|e| e.to_string())
}

impl crate::app::App {
    /// Schedule `name` to be re-run, as `/research schedule` does.
    ///
    /// The schedule is a job named [`research_job_id`] owned by
    /// [`RESEARCH_AGENT`]; an existing schedule of the item is replaced.
    ///
    /// # Arguments
    /// * `name` - the research item name.
    /// * `cadence` - `daily`, `weekly`, `monthly` or a schedule expression.
    /// * `notify_always` - alert after every run, not only on change.
    ///
    /// # Returns
    /// A line naming the schedule and its first run.
    ///
    /// # Errors
    /// A message when the item does not exist, has no recorded command to
    /// replay, or the schedule is not valid, and when another project has
    /// scheduled an item of this name.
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
        let id = research_job_id(name);
        if self.has_own_schedule(name)? {
            self.scheduled_delete(&app_key(&id))?;
        }
        let line = self.scheduled_add(
            &id,
            RESEARCH_AGENT,
            &schedule,
            &research_job_prompt(name, notify_always),
            true,
        )?;
        self.status = format!("research: scheduled '{name}'");
        Ok(line)
    }

    /// The [`span_warning`] for running item `name` at `cadence`, from the
    /// command its report records.
    ///
    /// # Arguments
    /// * `name` - the research item name.
    /// * `cadence` - `daily`, `weekly`, `monthly` or a schedule expression.
    #[must_use]
    pub fn research_span_warning(&self, name: &str, cadence: &str) -> Option<String> {
        let name = ResearchName::try_new(name).ok()?;
        let dir = ResearchIo::item_dir(&self.cwd_path.join("research"), &name);
        let text = read_frontmatter_block(&report_path(&dir)?)?;
        let (frontmatter, _) = ResearchIo::split_frontmatter(&text);
        let item = ResearchItem::from_frontmatter(&frontmatter).ok()?;
        span_warning(&item.invocation?, cadence)
    }

    /// Remove `name`'s schedule, as `/research unschedule` does.
    ///
    /// # Errors
    /// A message when the item has no schedule, the schedule is that of another
    /// project, or the delete fails.
    pub fn research_unschedule(&mut self, name: &str) -> Result<String, String> {
        if !self.has_own_schedule(name)? {
            return Err(format!("research/{name} is not scheduled"));
        }
        let line = self.scheduled_delete(&app_key(&research_job_id(name)))?;
        self.status = format!("research: unscheduled '{name}'");
        Ok(line)
    }

    /// Whether the open project has scheduled its item `name`.
    ///
    /// # Errors
    /// A message naming the folder of the other project when that one has an
    /// item of this name scheduled, or the message of the database.
    fn has_own_schedule(&self, name: &str) -> Result<bool, String> {
        let job = self.storage.app_job(&research_job_id(name));
        match job.map_err(|e| format!("failed to read the scheduled jobs: {e}"))? {
            Some(job) if same_folder(Path::new(&job.directory), &self.cwd_path) => Ok(true),
            Some(job) => Err(format!(
                "research/{name} is already scheduled by {}",
                job.directory
            )),
            None => Ok(false),
        }
    }

    /// Every research schedule of the open project, by item name, for the List
    /// dialog's **Next update** column.
    ///
    /// # Returns
    /// `(name, due summary)` for each research schedule, the summary as the
    /// dialog of scheduled jobs words it (`next 2026-01-02 10:00 +01:00 (in 5h)`).
    #[must_use]
    pub fn research_schedules(&self) -> Vec<(String, String)> {
        let now = chrono::Utc::now();
        let zone = *chrono::Local::now().offset();
        self.storage
            .list_readable_app_jobs()
            .unwrap_or_default()
            .0
            .into_iter()
            .filter(|job| job.agent() == Some(RESEARCH_AGENT))
            .filter(|job| same_folder(Path::new(&job.directory), &self.cwd_path))
            .filter_map(|job| {
                let JobWork::Agent { prompt, .. } = &job.work else {
                    return None;
                };
                let (name, _) = parse_research_job_prompt(prompt)?;
                Some((name, crate::scheduled_panel::due_summary(&job, now, zone)))
            })
            .collect()
    }
}
