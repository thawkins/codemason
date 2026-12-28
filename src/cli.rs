//! CLI helper functions extracted from `main.rs` (REMPLAN.md M9/T9.4).
//!
//! Contains `run_orchestration_example` and `handle_research_command_with_model`,
//! plus the `ResearchCommands` clap subcommand enum.

use anyhow::Result;

use crate::cli_out::{cliprint, cliprint_err, cliprintln, cliprintln_err};
use codemason_agent::scheduled::{ConfigSource, FinishedRun, JobEngine, StartError};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::{event::EventBus, storage::Storage};
use codemason_app_core::app::quit::MCP_SHUTDOWN_TIMEOUT;
use codemason_types::sanitize_terminal::sanitize_terminal;

/// A typed process exit requested by a CLI handler.
///
/// ANTIPAT A-04/I-05: the CLI handlers previously called `std::process::exit`
/// directly, which bypassed `main`'s clean-exit crash marker and the runtime
/// `shutdown_timeout`. They now *return* this error; `main` performs the single
/// exit after its cleanup runs. The taxonomy is fixed: usage/validation errors
/// are code 2, runtime failures are code 1, a workflow run that waits for an
/// approval is code 3, and one interrupted with Ctrl+C is code 130.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliExit {
    /// The process exit code to use.
    pub code: i32,
}

impl CliExit {
    /// A usage / validation error (exit code 2).
    #[must_use]
    pub const fn usage() -> Self {
        Self { code: 2 }
    }

    /// A runtime failure (exit code 1).
    #[must_use]
    pub const fn failure() -> Self {
        Self { code: 1 }
    }

    /// A workflow run that waits for an approval (exit code 3).
    #[must_use]
    pub const fn waiting() -> Self {
        Self { code: 3 }
    }

    /// A command interrupted with Ctrl+C (exit code 130, as from a shell).
    #[must_use]
    pub const fn interrupted() -> Self {
        Self { code: 130 }
    }
}

impl std::fmt::Display for CliExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cli exit code {}", self.code)
    }
}

impl std::error::Error for CliExit {}

/// Print the FR-016 wire matrix - one row per registered provider - and return.
///
/// Builds the default provider registry, takes the ids it actually registered
/// (so the table's rows come from the registry rather than a hand-maintained
/// list), and hands them to the pure
/// [`render`](codemason_llm::providers::wire::matrix::render) renderer. No provider
/// client is constructed, no request is made and no tool runs: the registry's
/// constructors only resolve base URLs and read local config, and the renderer
/// reads the `const` profile table.
///
/// # Errors
///
/// Returns a [`CliExit::failure`] (exit code 1, the runtime-failure code) when a
/// registered provider has no row in
/// [`PROVIDER_WIRE`](codemason_llm::providers::wire::profile_table::PROVIDER_WIRE).
/// That is a broken build rather than a mistyped flag, hence 1 and not 2.
pub fn handle_wire_matrix_command() -> Result<()> {
    let registry = codemason_llm::providers::create_default_registry();
    let mut ids: Vec<String> = registry.list().into_iter().map(|p| p.id).collect();
    ids.sort();
    let borrowed: Vec<&str> = ids.iter().map(String::as_str).collect();
    match codemason_llm::providers::wire::matrix::render(&borrowed) {
        Ok(table) => {
            cliprint!("{table}");
            Ok(())
        }
        Err(missing) => {
            cliprintln_err!("codemason: {missing}");
            cliprintln_err!(
                "codemason: every registered provider needs a row in \
                 crates/codemason-llm/src/providers/wire/profile_table.rs (PROVIDER_WIRE)"
            );
            Err(CliExit::failure().into())
        }
    }
}

/// small CLI demo for orchestration
///
/// # Errors
///
/// Returns an error if job execution fails.
pub async fn run_orchestration_example() -> anyhow::Result<()> {
    tracing::info!("Running orchestration example");
    let registry = codemason_agent::orchestrator::AgentRegistry::new();

    use codemason_agent::orchestrator::{Coordinator, JobDescriptor, Responder};
    use futures::future::FutureExt;
    use std::sync::Arc;
    use tokio::time::Duration;
    use tokio::time::sleep;

    let responder_a: Responder =
        Arc::new(|payload: String| async move { format!("demo-a: {payload}") }.boxed());
    let responder_b: Responder = Arc::new(|payload: String| {
        async move {
            sleep(Duration::from_millis(30)).await;
            format!("demo-b: {payload}")
        }
        .boxed()
    });

    registry
        .register("demo-a", vec!["demo".to_string()], Some(responder_a))
        .await;
    registry
        .register("demo-b", vec!["demo".to_string()], Some(responder_b))
        .await;

    let coord = Coordinator::new(registry.clone());
    let desc = JobDescriptor {
        id: "demo-job".to_string(),
        required_capabilities: vec!["demo".to_string()],
        payload: "payload".to_string(),
    };

    let res = coord.start_job_sync(desc).await?;
    cliprintln!("Orchestration sync result:\n{res}");

    Ok(())
}

#[derive(clap::Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum ResearchCommands {
    /// Run a gathering session and create a research item.
    #[command(
        after_help = "Tuning flags (models, concurrency, timeouts, retries, source and \
                      output caps) are listed by --help. Set them once under `research` \
                      in codemason.json (`research.limits`, `research.models`); a flag \
                      overrides the setting for one run."
    )]
    Create {
        /// Research name (URL-safe identifier)
        #[arg(value_name = "NAME")]
        name: String,
        /// Stream every session event as a `codemason-research: {json}` line on
        /// stdout, for a pipe. Without it, a readable line for each phase goes
        /// to stderr and stdout keeps only the run's summary.
        #[arg(long)]
        json: bool,
        /// Topic description (the positional words after the name). Optional
        /// when `--from-urls` or `--from-files` is supplied; in that case the
        /// fetched or extracted content becomes the research subject. Flags may
        /// appear before or after the topic; an unknown flag is an error rather
        /// than topic text.
        #[arg(value_name = "TOPIC", num_args = 0.., required = false)]
        topic: Vec<String>,
        /// Fetch one or more URLs and use their content as the research
        /// subject in place of (or alongside) an explicit topic. Each page is
        /// captured as a primary source; web search still runs. Repeat the
        /// flag to seed multiple pages. `--from-urls` is an alias.
        #[arg(long = "from-url", value_name = "URL", visible_alias = "from-urls")]
        from_urls: Vec<String>,
        /// Extract one or more local documents and use their content as the
        /// research subject in place of (or alongside) an explicit topic.
        /// Supported formats: PDF, DOCX, XLSX, PPTX, ODT, ODS, ODP, TXT, and
        /// MD. The extracted content is captured as the primary source; web
        /// search still runs using the derived topic. Repeat the flag to
        /// seed multiple files. `--from-files` is an alias.
        #[arg(long = "from-file", value_name = "PATH", visible_alias = "from-files")]
        from_files: Vec<String>,
        /// Research mode: tiered|supervisor|competitive (competitive implies
        /// --format comparison-table unless an explicit --format is supplied)
        /// (see --type compare)
        #[arg(long, value_name = "MODE", hide_short_help = true)]
        mode: Option<String>,
        /// Maximum parallel researcher agents in supervisor/competitive modes
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_concurrent_research_units: Option<usize>,
        /// Number of gathering iterations
        #[arg(long, hide_short_help = true)]
        iterations: Option<u32>,
        /// Research depth: shallow|standard|deep
        #[arg(long)]
        depth: Option<String>,
        /// Research tier: light|full|dissertation
        #[arg(long, value_name = "TIER")]
        tier: Option<String>,
        /// Chapters a dissertation-tier run partitions its topic into
        /// (default 5, max 12)
        #[arg(long, value_name = "N", hide_short_help = true)]
        chapter_count: Option<usize>,
        /// Output format: report|executive-summary|comparison-table|source-bibliography|imrad|newsletter
        /// (defaulted to comparison-table when --mode competitive is set)
        #[arg(long)]
        format: Option<String>,
        /// Optional extra sources directory (FR-019)
        #[arg(long, hide_short_help = true)]
        sources_dir: Option<String>,
        /// Optional template name (FR-020)
        #[arg(long, hide_short_help = true)]
        template: Option<String>,
        /// Override the maximum number of candidate pages fetched in
        /// parallel during the web-gathering phase (default 10). The old
        /// spelling `--fetch-concurrently` still parses.
        #[arg(
            long,
            value_name = "N",
            alias = "fetch-concurrently",
            hide_short_help = true
        )]
        fetch_concurrency: Option<usize>,
        /// Include the local-file scanning phase
        #[arg(long)]
        use_local: bool,
        /// Include the prior-spec cross-reference phase
        #[arg(long, hide_short_help = true)]
        use_specs: bool,
        /// Keep low-relevance web sources instead of filtering them out.
        #[arg(long, hide_short_help = true)]
        use_low_relevance: bool,
        /// Re-enable scholarly search engines (e.g. OpenAlex) during web
        /// gathering. Scholarly engines are excluded by default; `--papers`
        /// opts back in for academic topics.
        #[arg(long)]
        papers: bool,
        /// Does nothing: PDFs are always read. Accepted for older commands.
        #[arg(long, hide = true)]
        use_pdf: bool,
        /// Force open-access recovery on for this run. Overrides
        /// `research.open_access_recovery` in codemason.json.
        #[arg(long, overrides_with = "no_oa", hide_short_help = true)]
        oa_enable: bool,
        /// Force open-access recovery off for this run, overriding
        /// `research.open_access_recovery` in codemason.json.
        #[arg(long, overrides_with = "oa_enable", hide_short_help = true)]
        no_oa: bool,
        /// Override the maximum number of local scoring/spec-scan tasks that run
        /// in parallel during the local-gathering phase (default 8).
        #[arg(long, value_name = "N", hide_short_help = true)]
        local_concurrently: Option<usize>,
        /// Override the per-page fetch timeout in seconds (default 30).
        #[arg(long, value_name = "N", hide_short_help = true)]
        fetch_timeout_secs: Option<u64>,
        /// Optional wall-clock timeout for the entire web-gathering phase in
        /// seconds (Milestone H-001). When set, the phase is aborted if it
        /// exceeds this duration and a diagnostic is emitted. `--web-time` is
        /// the preferred short alias.
        #[arg(
            long,
            value_name = "N",
            visible_alias = "web-time",
            hide_short_help = true
        )]
        web_phase_timeout_secs: Option<u64>,
        /// Optional wall-clock timeout for the entire local-gathering phase in
        /// seconds (Milestone H-001).
        #[arg(long, value_name = "N", hide_short_help = true)]
        local_phase_timeout_secs: Option<u64>,
        /// Maximum retry attempts for a failed sub-query search (Milestone H-002).
        /// Defaults to 2. `0` disables retries.
        #[arg(long, value_name = "N", hide_short_help = true)]
        search_max_retries: Option<u32>,
        /// Base delay in milliseconds for the first search-retry backoff
        /// (Milestone H-002). Defaults to 200 ms.
        #[arg(long, value_name = "N", hide_short_help = true)]
        search_retry_base_delay_ms: Option<u64>,
        /// Hard cap on the total number of web-search calls the run may issue,
        /// shared across all supervisor/competitive researchers and retries.
        /// When the cap is reached the run proceeds with the sources gathered
        /// so far instead of failing. Omit for no cap.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_search_calls: Option<usize>,
        /// Maximum number of search queries generated by the topic
        /// decomposition process (default 20, or `research.max_queries` from
        /// codemason.json). `0` means unbounded.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_queries: Option<usize>,
        /// Maximum number of concepts rendered in the research report
        /// (default 5, or `research.max_concepts` from codemason.json). `0` means
        /// unbounded.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_concepts: Option<usize>,
        /// Maximum number of findings rendered in the research report
        /// (default 20, or `research.max_findings` from codemason.json). `0`
        /// means unbounded.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_findings: Option<usize>,
        /// Do not ask a clarifying question, overriding `research.clarify`.
        #[arg(long, overrides_with = "clarify", hide_short_help = true)]
        no_clarify: bool,
        /// Ask a single clarifying question before web searches when the
        /// topic is ambiguous. Defaults to disabled; --clarify enables it.
        /// A switch: the word after it is topic text, not a value. Give a
        /// value only with `=` (`--clarify=false`).
        #[arg(
            long,
            value_name = "BOOL",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "true",
            overrides_with = "no_clarify"
        )]
        clarify: Option<bool>,
        /// Model for summarising fetched pages (default: the active model).
        #[arg(long, value_name = "MODEL", hide_short_help = true)]
        summarization_model: Option<String>,
        /// Model for the research (gathering) agents.
        #[arg(long, value_name = "MODEL", hide_short_help = true)]
        research_model: Option<String>,
        /// Model for compressing findings between iterations.
        #[arg(long, value_name = "MODEL", hide_short_help = true)]
        compression_model: Option<String>,
        /// Model for writing the final report.
        #[arg(long, value_name = "MODEL", hide_short_help = true)]
        final_report_model: Option<String>,
        /// Pages a search with --mode competitive, and pages for a follow-up
        /// pass of other reports (0 = derived from --depth).
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_web_results: Option<usize>,
        /// Maximum local files kept as sources.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_local_sources: Option<usize>,
        /// Maximum sources passed to the synthesis step.
        #[arg(long, value_name = "N", hide_short_help = true)]
        max_synthesis_sources: Option<usize>,
        /// A brief that steers the report: its audience, scope and emphasis.
        #[arg(long, value_name = "TEXT")]
        brief: Option<String>,
        /// Score the finished report and record the evaluation.
        #[arg(long)]
        evaluate: bool,
        /// Defang web source URLs in the generated `RESEARCH.md`: emit them in
        /// the `Sources` bullets and the `References Index` (and `CORPA.md`
        /// `Sources Reference`) as `hxxps://host[.]tld/...` code-span text
        /// instead of clickable links, so automated URL scanners do not flag
        /// or reject the document.
        #[arg(long, hide_short_help = true)]
        url_cloak: bool,
        /// Read pages without fetching or applying the `robots.txt` and
        /// `agents.txt` of their sites. By default a run keeps to them.
        #[arg(long, hide_short_help = true)]
        ignore_site_rules: bool,
        /// Reject web sources published longer ago than this span (`30d`
        /// days, `6m` months, `2y` years). When set, a web source that carries
        /// no publication date is rejected as well. When omitted, publication
        /// age is not filtered. `--max-age` is an alias.
        #[arg(long = "age", value_name = "SPAN", visible_alias = "max-age")]
        max_age: Option<String>,
        /// Keep web sources from these sites only (`example.com`; a site also
        /// covers its subdomains). Repeat the flag or separate with commas.
        #[arg(long = "site", value_name = "SITE", hide_short_help = true)]
        sites: Vec<String>,
        /// Drop web sources from these sites. Repeat or separate with commas.
        #[arg(long = "exclude-site", value_name = "SITE", hide_short_help = true)]
        exclude_sites: Vec<String>,
        /// Favour the `--site` sites instead of keeping only them.
        #[arg(long, hide_short_help = true)]
        prefer_sites: bool,
        /// Research type: report|compare|track (default report)
        #[arg(long = "type", value_name = "TYPE")]
        research_type: Option<String>,
        /// An option to compare (repeatable; needs --type compare)
        #[arg(long = "alternative", value_name = "NAME")]
        alternatives: Vec<String>,
        /// What to compare or watch (repeatable; needs --type compare or track)
        #[arg(long = "property", value_name = "TEXT")]
        properties: Vec<String>,
        /// Do not pause to review the plan (--type compare or track)
        #[arg(long)]
        no_review: bool,
    },
    /// List research items
    List {
        /// Include archived items
        #[arg(long)]
        all: bool,
        /// Output as a JSON array (one object per item)
        #[arg(long)]
        json: bool,
    },
    /// Rebuild research/INDEX.md and research/.index.json from every item on disk
    Reindex,
    /// Print the effective `research` settings (codemason.json over the
    /// built-in defaults) as JSON
    Config,
    /// Print the absolute path of a research item's RESEARCH.md
    Open {
        /// Research name
        name: String,
    },
    /// Full-text search across all RESEARCH.md files
    Search {
        /// Emit JSON instead of a table (give it before the query)
        #[arg(long)]
        json: bool,
        /// Search query
        #[arg(value_name = "QUERY", trailing_var_arg = true)]
        query: Vec<String>,
    },
    /// Show metadata for a single research item
    Show {
        /// Research name
        name: String,
        /// Emit JSON instead of a human-readable summary
        #[arg(long)]
        json: bool,
    },
    /// Delete a research item
    Delete {
        /// Research name
        name: String,
        /// Skip the confirmation prompt
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Archive a research item
    Archive {
        /// Research name
        name: String,
    },
    /// Return an archived research item to the list
    Unarchive {
        /// Research name
        name: String,
    },
    /// Continue a stopped research item, optionally with a follow-up message;
    /// a run stopped after gathering resumes from its checkpoint
    #[command(alias = "resume")]
    Continue {
        /// Research name
        name: String,
        /// Stream every session event as a `codemason-research: {json}` line on
        /// stdout, for a pipe. Without it, a readable line for each phase goes
        /// to stderr and stdout keeps only the run's summary.
        #[arg(long)]
        json: bool,
        /// Optional follow-up message to add to the research plan
        #[arg(value_name = "MESSAGE", trailing_var_arg = true, num_args = 0..)]
        message: Vec<String>,
    },
    /// Replay the invocation recorded in a research item's frontmatter and
    /// overwrite its RESEARCH.md (and associated files) with a fresh run.
    /// `--type track` turns a finished report into a tracker
    Update {
        /// Research name
        name: String,
        /// Turn a finished report into a tracker: only `track` can be given
        #[arg(long = "type", value_name = "TYPE")]
        research_type: Option<String>,
        /// What to watch (repeatable; needs --type track)
        #[arg(long = "property", value_name = "TEXT")]
        properties: Vec<String>,
        /// Do not pause to review what to watch (needs --type track)
        #[arg(long)]
        no_review: bool,
        /// Stream every session event as a `codemason-research: {json}` line on
        /// stdout, for a pipe. Without it, a readable line for each phase goes
        /// to stderr and stdout keeps only the run's summary.
        #[arg(long)]
        json: bool,
    },
    /// Export the newest report of a research item, or a tracker's newest
    /// newsletter, to `research/<name>/export/` as PDF, DOCX, HTML, BibTeX or
    /// RIS.
    Export {
        /// Research name
        name: String,
        /// Export format: pdf, docx, html, bib or ris.
        #[arg(long, value_name = "FORMAT", default_value = "pdf")]
        format: String,
        /// Export the newest newsletter of a tracker (`--type track`) instead
        /// of the report.
        #[arg(long)]
        update: bool,
    },
    /// Extract top 10 concepts from the web-source documents under a research
    /// item and write them to `CONCEPTS.md`.
    Cluster {
        /// Research name
        name: String,
        /// Overwrite an existing `CONCEPTS.md` without prompting.
        #[arg(long)]
        force: bool,
    },
    /// Diff two dated reports of a research item into a rendered deck
    /// (`DECK-<YYYY-MM-DD>.md`).
    Deck {
        /// Research name
        name: String,
        /// Older (baseline) report's `YYYY-MM-DD` stamp. Alone, it pairs with
        /// the next newer dated report.
        #[arg(long, value_name = "DATE")]
        from: Option<String>,
        /// Newer (current) report's `YYYY-MM-DD` stamp. Alone, it pairs with
        /// the next older dated report.
        #[arg(long, value_name = "DATE")]
        to: Option<String>,
        /// Comma-separated element names to restrict the deck to
        /// (e.g. `concepts,findings`). Omit for every element. The accepted
        /// values are printed by `--help`'s sibling on the TUI side; an unknown
        /// name is a usage error that lists them.
        #[arg(long, value_name = "LIST")]
        elements: Option<String>,
        /// Also emit a slide for an element whose items are all unchanged.
        #[arg(long)]
        include_old: bool,
        /// Write the deck here instead of the default
        /// `DECK-<YYYY-MM-DD>.md` in the item directory.
        #[arg(long, value_name = "PATH")]
        out: Option<String>,
        /// Overwrite an existing deck file.
        #[arg(long)]
        force: bool,
    },
}

/// Parse the `--age <span>` value from the Clap layer into the research
/// layer's cut-off type, rejecting a malformed span as a usage error.
///
/// # Errors
///
/// Returns a [`CliExit::usage`] (exit code 2) when `span` is not a valid
/// `--age` value such as `30d`, `6m`, or `2y`.
fn parse_age_span(span: Option<String>) -> Result<Option<codemason_research::AgeSpan>> {
    let Some(span) = span else {
        return Ok(None);
    };
    match codemason_research::AgeSpan::parse(&span) {
        Ok(parsed) => Ok(Some(parsed)),
        Err(e) => {
            cliprintln_err!("codemason: invalid --age value '{span}': {e}");
            Err(CliExit::usage().into())
        }
    }
}

/// The stderr progress reporter a one-shot CLI `research deck` run uses
/// (spec `diffdeck` FR-031).
///
/// The CLI is a presentation surface, so it prints progress rather than logging
/// it: one `codemason-research: <stage> ...` line as each stage begins, the `N of M`
/// counter for a countable stage, and a closing line as each stage completes.
/// Reports go to stderr so the machine-readable JSON line on stdout stays a
/// single parseable record for a piped consumer.
///
/// A stage with no unit count prints one line when it starts and one when it
/// ends; a countable stage (finding paragraphs, exported slides) additionally
/// prints each unit, which is what makes a long enrichment or export visible.
struct CliDeckProgress;

impl codemason_research::deck_progress::DeckProgress for CliDeckProgress {
    fn report(&self, event: &codemason_research::deck_progress::DeckEvent) {
        use codemason_research::deck_progress::DeckStepStatus;

        // A per-unit report is the noisy case: it is printed once per finding or
        // per slide, so it carries its counter and nothing else.
        if let Some((completed, total)) = event.unit() {
            cliprintln_err!(
                "codemason-research: deck {} [{completed}/{total}] {}",
                event.stage.label(),
                event.detail
            );
            return;
        }
        match event.status {
            DeckStepStatus::Started => cliprintln_err!(
                "codemason-research: deck {} ... {}",
                event.stage.label(),
                event.detail
            ),
            DeckStepStatus::Done => cliprintln_err!(
                "codemason-research: deck {} done - {}",
                event.stage.label(),
                event.detail
            ),
            DeckStepStatus::Skipped => cliprintln_err!(
                "codemason-research: deck {} skipped - {}",
                event.stage.label(),
                event.detail
            ),
        }
    }
}

/// Build a PowerPoint deck sink for a one-shot CLI `research deck` run.
///
/// The CLI has no long-lived session and so no shared MCP client. This connects
/// the MCP servers the same configuration the TUI would start, builds a sink
/// over them, and returns it for the deck run. The caller drops it afterwards.
///
/// A server that cannot be reached, or a configuration with no
/// PowerPoint-capable server at all, yields `None`: the deck run then records
/// [`codemason_research::deck_pptx::DeckPptxOutcome::Unavailable`] and still writes
/// the markdown deck. Connecting here is best-effort by design - a broken MCP
/// server must never stop a user writing a deck.
async fn connect_cli_deck_sink(
    config: &codemason_config::Config,
) -> Option<std::sync::Arc<dyn codemason_research::deck_pptx::DeckSlideSink>> {
    let working_dir = std::env::current_dir().ok()?;
    let configs = codemason_agent::plugin::plugin_mcp_servers(&working_dir, &config.mcp);
    if configs.is_empty() {
        return None;
    }
    let ledger = codemason_agent::mcp::McpEnableLedger::load();
    let mut client = codemason_agent::mcp::McpClient::new();
    let mut connected = 0usize;
    for (id, cfg) in configs {
        if !codemason_agent::mcp::is_server_enabled(&cfg, &ledger, &id) {
            continue;
        }
        match client.connect(&id, cfg).await {
            Ok(()) => connected += 1,
            Err(e) => tracing::debug!(
                server = %id,
                error = %e,
                "research deck: MCP server connect failed; continuing without it"
            ),
        }
    }
    if connected == 0 {
        client.shutdown().await;
        return None;
    }
    Some(
        std::sync::Arc::new(codemason_agent::mcp::deck_sink::McpDeckSink::new(
            std::sync::Arc::new(tokio::sync::RwLock::new(client)),
        )) as std::sync::Arc<dyn codemason_research::deck_pptx::DeckSlideSink>,
    )
}

/// Parse the `--elements <list>` value from the Clap layer into the deck
/// layer's element selection (spec `diffdeck` FR-014).
///
/// Resolution goes through the same [`codemason_research::deck::DeckElement::from_name`]
/// the TUI's `/research deck --elements` uses, so the two surfaces accept exactly
/// the same spellings. An empty or absent list means "no filter". A name that
/// names no element is a usage error that shows both the offending value and the
/// accepted names (FR-014), never a silently narrowed deck.
///
/// # Errors
///
/// Returns a [`CliExit::usage`] (exit code 2) when an entry does not name one of
/// the six deck elements.
fn parse_deck_elements_arg(
    list: Option<&str>,
) -> Result<Vec<codemason_research::deck::DeckElement>> {
    let Some(list) = list else {
        return Ok(Vec::new());
    };
    let mut selected: Vec<codemason_research::deck::DeckElement> = Vec::new();
    for entry in list.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        match codemason_research::deck::DeckElement::from_name(entry) {
            Some(element) => {
                if !selected.contains(&element) {
                    selected.push(element);
                }
            }
            None => {
                cliprintln_err!(
                    "codemason-research: unknown deck element '{entry}'. Accepted values: {}.",
                    codemason_research::cli::deck_element_names()
                );
                return Err(CliExit::usage().into());
            }
        }
    }
    // The deck writes its slides in FR-003 precedence order whichever order the
    // user listed them in, so the selection is normalised here too.
    selected.sort_unstable();
    Ok(selected)
}

/// A cancel handle that fires on the first Ctrl-C (R-20).
///
/// A research run is cancelled rather than killed, so the item is put back to
/// the status it had and no `InProgress` is left on disk. Only the commands
/// that run a research session install it: the handler replaces the default
/// SIGINT exit for the rest of the process.
fn cancel_on_ctrl_c() -> codemason_research::RunCancel {
    let cancel = codemason_research::RunCancel::new();
    let on_signal = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cliprintln_err!("codemason-research: cancelling (Ctrl-C again to quit)...");
            on_signal.cancel();
        }
        // The handler stays installed, so without this a second Ctrl-C would
        // be swallowed instead of ending a command that is slow to stop.
        if tokio::signal::ctrl_c().await.is_ok() {
            std::process::exit(130);
        }
    });
    cancel
}

/// Read a clarification answer from `read`, or `None` when `cancel` fires
/// first (Ctrl-C at the prompt).
///
/// The blocking read runs on its own thread so the cancel can win: a plain
/// `read_line` on the runtime thread cannot be interrupted, and the run's
/// cancel token is never consulted at the prompt.
///
/// # Errors
///
/// Returns the read's I/O error.
async fn read_answer_or_cancel<F>(
    read: F,
    cancel: &codemason_research::RunCancel,
) -> std::io::Result<Option<String>>
where
    F: FnOnce() -> std::io::Result<String> + Send + 'static,
{
    let reader = tokio::task::spawn_blocking(read);
    tokio::select! {
        answer = reader => match answer {
            Ok(answer) => answer.map(Some),
            Err(e) => Err(std::io::Error::other(e)),
        },
        () = cancel.cancelled() => Ok(None),
    }
}

/// Read one line from stdin.
fn read_stdin_line() -> std::io::Result<String> {
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer)
}

/// Map the parsed `cdmn research` clap command onto the research crate's
/// command, the one every surface (slash, GUI, HTTP) runs.
///
/// Every create option maps one-to-one (R-44), so a CLI run can set what the
/// slash command and the GUI can.
///
/// # Errors
///
/// A usage error for a create with no topic, URL or file, an unreadable
/// `--age` span, or an unknown deck element.
fn research_cli_command(
    command: ResearchCommands,
) -> Result<codemason_research::cli::ResearchCliCommand> {
    use codemason_research::cli::ResearchCliCommand;
    Ok(match command {
        ResearchCommands::Create {
            name,
            topic,
            from_urls,
            from_files,
            mode,
            max_concurrent_research_units,
            iterations,
            depth,
            tier,
            chapter_count,
            format,
            sources_dir,
            template,
            fetch_concurrency,
            use_local,
            use_specs,
            use_low_relevance,
            papers,
            use_pdf,
            oa_enable,
            no_oa,
            local_concurrently,
            fetch_timeout_secs,
            web_phase_timeout_secs,
            local_phase_timeout_secs,
            search_max_retries,
            search_retry_base_delay_ms,
            max_search_calls,
            max_queries,
            max_concepts,
            max_findings,
            no_clarify,
            clarify,
            summarization_model,
            research_model,
            compression_model,
            final_report_model,
            max_web_results,
            max_local_sources,
            max_synthesis_sources,
            brief,
            evaluate,
            url_cloak,
            ignore_site_rules,
            max_age,
            sites,
            exclude_sites,
            prefer_sites,
            research_type,
            alternatives,
            properties,
            no_review,
            json: _,
        } => {
            let topic = topic.join(" ");
            if topic.is_empty() && from_urls.is_empty() && from_files.is_empty() {
                cliprintln_err!(
                    "codemason-research: usage: cdmn research create <name> <topic...> [--from-url <URL>] [--from-file <PATH>]"
                );
                return Err(CliExit::usage().into());
            }
            ResearchCliCommand::Create {
                name,
                topic,
                from_urls,
                from_files,
                iterations,
                depth,
                tier,
                chapter_count,
                mode,
                summarization_model,
                research_model,
                compression_model,
                final_report_model,
                max_concurrent_research_units,
                // Unset leaves the default (off) to the run.
                clarify: match (clarify, no_clarify) {
                    (Some(value), _) => Some(value),
                    (None, true) => Some(false),
                    (None, false) => None,
                },
                format,
                sources_dir,
                template,
                fetch_concurrency,
                use_local,
                use_specs,
                use_low_relevance,
                papers,
                use_pdf,
                oa_recovery: match (oa_enable, no_oa) {
                    (true, _) => Some(true),
                    (_, true) => Some(false),
                    _ => None,
                },
                local_concurrency: local_concurrently,
                fetch_timeout_secs,
                web_phase_timeout_secs,
                local_phase_timeout_secs,
                search_max_retries,
                search_retry_base_delay_ms,
                max_search_calls,
                max_queries,
                max_web_results,
                max_local_sources,
                max_synthesis_sources,
                max_concepts,
                max_findings,
                brief,
                evaluate,
                // The CLI has no plan gate, so it never pauses for review.
                review_plan: false,
                collection: None,
                tags: Vec::new(),
                url_cloak,
                ignore_site_rules,
                max_age: parse_age_span(max_age)?,
                domain_filter: codemason_research::DomainFilter::new(
                    sites
                        .iter()
                        .flat_map(|s| codemason_research::domain_filter::split_site_list(s)),
                    exclude_sites
                        .iter()
                        .flat_map(|s| codemason_research::domain_filter::split_site_list(s)),
                    prefer_sites,
                ),
                research_type,
                alternatives,
                properties,
                no_review,
            }
        }
        ResearchCommands::List { all, json } => ResearchCliCommand::List { all, json },
        ResearchCommands::Reindex => ResearchCliCommand::Reindex,
        ResearchCommands::Config => ResearchCliCommand::Config,
        ResearchCommands::Open { name } => ResearchCliCommand::Open { name },
        ResearchCommands::Search { json, query } => ResearchCliCommand::Search {
            query: query.join(" "),
            json,
        },
        ResearchCommands::Show { name, json } => ResearchCliCommand::Show { name, json },
        ResearchCommands::Delete { name, yes } => ResearchCliCommand::Delete { name, yes },
        ResearchCommands::Archive { name } => ResearchCliCommand::Archive { name },
        ResearchCommands::Unarchive { name } => ResearchCliCommand::Unarchive { name },
        ResearchCommands::Continue { name, message, .. } => ResearchCliCommand::Continue {
            name,
            message: if message.is_empty() {
                None
            } else {
                Some(message.join(" "))
            },
        },
        ResearchCommands::Update {
            name,
            research_type,
            properties,
            no_review,
            json: _,
        } => {
            let from = codemason_research::TrackFrom {
                properties,
                no_review,
            };
            match codemason_research::cli::track_from(research_type.as_deref(), from) {
                Ok(track) => ResearchCliCommand::Update { name, track },
                Err(message) => {
                    cliprintln_err!("codemason-research: {message}");
                    return Err(CliExit::usage().into());
                }
            }
        }
        ResearchCommands::Cluster { name, force } => ResearchCliCommand::Cluster { name, force },
        ResearchCommands::Export {
            name,
            format,
            update,
        } => {
            let Some(format) = codemason_research::ExportFormat::parse(&format) else {
                cliprintln_err!(
                    "codemason-research: invalid --format `{format}`: expected pdf, docx, html, bib or ris"
                );
                return Err(CliExit::usage().into());
            };
            ResearchCliCommand::Export {
                name,
                format,
                update,
            }
        }
        ResearchCommands::Deck {
            name,
            from,
            to,
            elements,
            include_old,
            out,
            force,
        } => ResearchCliCommand::Deck {
            name,
            from,
            to,
            elements: parse_deck_elements_arg(elements.as_deref())?,
            include_old,
            out,
            force,
        },
    })
}

/// Record a CLI argv as a research invocation that replays exactly.
///
/// `research update` and `continue` read the recording back with the replay
/// tokenizer, which splits on spaces. A plain `join(" ")` would turn
/// `--brief "for senior engineers"` into a one-word brief, so a value holding
/// a space, quote or backslash is quoted (clap's `--flag=value` form is split
/// first in that case, so the quoted value stays a value).
///
/// # Arguments
/// * `args` - the process argv, binary first.
///
/// # Returns
/// The invocation string stored in the item's frontmatter.
fn record_cli_invocation(args: impl IntoIterator<Item = String>) -> String {
    // After clap's `--` terminator every argument is a literal, so the
    // terminator is left out and each later argument is quoted: the replay
    // parser reads a quoted token as a literal, never as a flag.
    let mut literal = false;
    args.into_iter()
        .filter_map(|arg| {
            if literal {
                return Some(codemason_research::cli::quote_recorded_value(&arg));
            }
            if arg == "--" {
                literal = true;
                return None;
            }
            Some(record_option(&arg))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a recorded value must be quoted to replay as one token.
fn recorded_needs_quotes(arg: &str) -> bool {
    arg.is_empty() || arg.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\')
}

/// Record one argument before any `--` terminator: quoted when it needs it,
/// with a quoted `--flag=value` split into `--flag` and the quoted value.
///
/// # Arguments
/// * `arg` - the argument.
///
/// # Returns
/// The recorded token or tokens.
fn record_option(arg: &str) -> String {
    let quote = |value: &str| {
        if recorded_needs_quotes(value) {
            codemason_research::cli::quote_recorded_value(value)
        } else {
            value.to_string()
        }
    };
    match arg.split_once('=') {
        // Only a value that needs quoting is split off; a plain
        // `--flag=value` stays whole, which the replay parser expands
        // (and maps `--clarify=false` to `--no-clarify`).
        Some((flag, value))
            if flag.starts_with("--")
                && !recorded_needs_quotes(flag)
                && recorded_needs_quotes(value) =>
        {
            format!("{flag} {}", quote(value))
        }
        _ => quote(arg),
    }
}

/// The refusal for `cdmn research create` on a name already on disk, or
/// `None` when the name is free.
///
/// The app and `POST /research` refuse an existing name (R-49); the CLI used
/// to re-run into it instead, so the three surfaces disagreed.
///
/// # Arguments
/// * `root` - the research root.
/// * `name` - the item name.
///
/// # Returns
/// The message to print, naming the commands that re-run or remove the item.
fn existing_item_refusal(root: &std::path::Path, name: &str) -> Option<String> {
    let research_name = codemason_research::ResearchName::try_new(name).ok()?;
    codemason_research::io::ResearchIo::item_dir(root, &research_name)
        .is_dir()
        .then(|| {
            format!(
                "{}. `cdmn research update {name}` runs it again, `cdmn research continue \
                 {name}` resumes it and `cdmn research delete {name}` removes it.",
                codemason_research::ResearchError::AlreadyExists(name.to_string())
            )
        })
}

/// Whether a CLI argv gives `--clarify` a spaced `true`/`false` value.
///
/// `--clarify` once took a spaced value. It is now a switch whose next word
/// is topic text, so `--clarify false` would read `false` as the name or
/// topic and turn clarification on; that spelling is refused instead. The
/// check runs on the raw argv because only there is the word's position
/// next to the flag still known. Arguments after `--` are literals.
///
/// # Arguments
/// * `args` - the process argv.
///
/// # Returns
/// `true` when `--clarify` is directly followed by `true` or `false`.
fn spaced_clarify_value(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| pair[0] == "--clarify" && matches!(pair[1].as_str(), "true" | "false"))
}

/// Build the run request for a parsed `create`, or `None` for any other
/// command.
///
/// Every field is forwarded (R-44 review): this is the one place a CLI create
/// option reaches the run, so a test can check each one arrives.
///
/// # Arguments
///
/// * `command` - the parsed command.
/// * `invocation` - the command line recorded for replay.
fn create_run_request(
    command: codemason_research::cli::ResearchCliCommand,
    invocation: Option<String>,
) -> Option<codemason_research::ResearchRunRequest> {
    // A refused combination gives no request rather than a report run.
    let recipe = command.recipe_options().ok()?;
    let codemason_research::cli::ResearchCliCommand::Create {
        name,
        topic,
        from_urls,
        from_files,
        iterations,
        depth,
        tier,
        chapter_count,
        mode,
        research_model,
        compression_model,
        final_report_model,
        max_concurrent_research_units,
        clarify,
        format,
        sources_dir,
        template,
        fetch_concurrency,
        use_local,
        use_specs,
        use_low_relevance,
        papers,
        use_pdf,
        local_concurrency,
        fetch_timeout_secs,
        web_phase_timeout_secs,
        local_phase_timeout_secs,
        search_max_retries,
        search_retry_base_delay_ms,
        max_web_results,
        max_search_calls,
        max_local_sources,
        max_synthesis_sources,
        brief,
        evaluate,
        review_plan: _,
        collection,
        tags,
        url_cloak,
        ignore_site_rules,
        max_age,
        summarization_model,
        oa_recovery,
        max_queries,
        max_concepts,
        max_findings,
        domain_filter,
        research_type: _,
        alternatives: _,
        properties: _,
        no_review: _,
    } = command
    else {
        return None;
    };
    // Every field is bound (no `..`), so an option added to the
    // command cannot be parsed and then silently dropped here.
    // Derive a human-readable item title that summarises the topic
    // (rather than truncating to its first word). Falls back to the
    // URL when only `--from-urls` was supplied, then the first file
    // path when only `--from-files` was supplied, then to "Research".
    let title = codemason_research::derive_title_files(
        &topic,
        from_urls.first().map(String::as_str),
        &from_files,
    );
    let req = codemason_research::ResearchRunRequest {
        name: name.clone(),
        topic,
        title: Some(title.clone()),
        from_urls,
        from_files,
        sources_dir,
        template,
        depth,
        tier,
        chapter_count,
        mode,
        clarify,
        iterations,
        output_format: format,
        use_local,
        use_specs,
        use_low_relevance,
        papers,
        use_pdf,
        fetch_concurrency,
        local_concurrency,
        fetch_timeout_secs,
        web_phase_timeout_secs,
        local_phase_timeout_secs,
        search_max_retries,
        search_retry_base_delay_ms,
        max_web_results,
        max_search_calls,
        max_local_sources,
        max_synthesis_sources,
        brief,
        summarization_model,
        research_model,
        compression_model,
        final_report_model,
        max_concurrent_research_units,
        open_access_recovery: oa_recovery,
        max_queries,
        max_concepts,
        max_findings,
        // `--evaluate` given -> Some(true); omitted -> None, so the
        // configured `research.evaluate.enabled` applies.
        evaluate: evaluate.then_some(true),
        review_plan: false,
        collection,
        tags,
        url_cloak,
        ignore_site_rules,
        max_age,
        domain_filter,
        // The verbatim command line, for frontmatter replay.
        invocation,
        recipe,
        ignored_settings: Vec::new(),
        dropped_options: Vec::new(),
    };
    Some(req)
}

/// Dispatch `cdmn research ...` sub-commands to the `codemason-research`
/// crate. A session run prints a readable line per phase on stderr; with
/// `--json` it emits a `codemason-research:` JSON line for each event on
/// stdout instead, so the output is machine-parseable even when the session
/// produces many sources (T-035, R-40b).
/// The registry is what lets the `/research deck` enrichment stage reach the
/// selected model (spec `diffdeck` FR-023, FR-024). Passing `None` leaves the
/// deck on its deterministic enrichment, so a caller without a registry still
/// gets every other requirement's behaviour and the deck never fails for want
/// of a provider.
///
/// `startup_config` is the configuration `main` loaded (from `--config <file>`
/// when given). Every research path reads it rather than reloading the
/// default `codemason.json` chain, so a `--config` file's settings apply.
pub async fn handle_research_command_with_model(
    command: ResearchCommands,
    startup_config: std::sync::Arc<codemason_config::Config>,
    active_model: Option<codemason_agent::agent::ModelRef>,
    storage: Option<std::sync::Arc<Storage>>,
    provider_registry: Option<std::sync::Arc<codemason_agent::provider::ProviderRegistry>>,
) -> Result<()> {
    use codemason_research::cli::ResearchCliCommand;
    use codemason_research::{ResearchManager, SessionEvent, SessionObserver};
    use std::sync::Arc;

    // Wire the session through an observer: readable lines for a person, or
    // with `--json` the event stream a CLI consumer (e.g. `jq -R '.payload'`)
    // can pipe. Shared by the `create`, `continue` and `update` subcommands.
    // R-40b: readable phase lines on stderr by default; `--json` streams every
    // event on stdout instead, as this observer always did before.
    //
    // R-51: it also times each phase from the phase events and, once the run
    // returns, prints the run's work (time, LLM calls, tokens, bytes) on
    // stderr. The CLI runs one session per process, so the process-wide
    // counters' difference is exactly this run's.
    struct CliObserver {
        json: bool,
        counters: codemason_research::run_counters::RunCounters,
        clock: std::sync::Mutex<Option<codemason_research::run_counters::PhaseClock>>,
    }
    impl CliObserver {
        fn new(json: bool) -> Arc<Self> {
            Arc::new(Self {
                json,
                counters: codemason_research::run_counters::RunCounters::snapshot(),
                clock: std::sync::Mutex::new(Some(
                    codemason_research::run_counters::PhaseClock::new(),
                )),
            })
        }
        /// Print the run's work summary; a second call prints nothing.
        fn report(&self) {
            use codemason_research::run_counters::{RunCounters, summary_line};
            let clock = match self.clock.lock() {
                Ok(mut guard) => guard.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            if let Some(clock) = clock {
                let (total, phases) = clock.finish();
                let counters = RunCounters::snapshot().since(self.counters);
                cliprintln_err!("{}", summary_line(total, &phases, counters));
            }
        }
    }
    impl SessionObserver for CliObserver {
        fn on_event(&self, event: SessionEvent) {
            if let SessionEvent::Phase { phase, .. } = &event {
                let mut guard = match self.clock.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if let Some(clock) = guard.as_mut() {
                    clock.enter(*phase);
                }
            }
            match codemason_research::render_session_event_cli(&event, self.json) {
                Some(codemason_research::CliEventLine::Stdout(line)) => cliprintln!("{line}"),
                Some(codemason_research::CliEventLine::Stderr(line)) => cliprintln_err!("{line}"),
                None => {}
            }
        }
    }
    let json_events = matches!(
        command,
        ResearchCommands::Create { json: true, .. }
            | ResearchCommands::Continue { json: true, .. }
            | ResearchCommands::Update { json: true, .. }
    );

    let working_dir = std::env::current_dir()?;
    let research_root = working_dir.join("research");
    let manager = ResearchManager::new(&research_root);

    // Use the caller's persistent storage when available so the research
    // pipeline can reach credentials stored with `codemason auth <provider> <key>`.
    // When running research as a bare CLI invocation (no main-session storage
    // was created), open the persistent database directly; fall back to
    // in-memory storage when the database cannot be opened.
    let research_storage = match storage {
        Some(s) => s,
        None => {
            let db_path = codemason_config::user_dirs::global_db_path().unwrap_or_else(|| {
                std::path::PathBuf::from(".")
                    .join("codemason")
                    .join("codemason.db")
            });
            match Storage::open(&db_path) {
                Ok(s) => Arc::new(s),
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        db_path = %db_path.display(),
                        "codemason-research: failed to open persistent storage; \
                         stored provider credentials unavailable"
                    );
                    Arc::new(Storage::open_in_memory()?)
                }
            }
        }
    };

    let cli_cmd = research_cli_command(command)?;
    match cli_cmd {
        ResearchCliCommand::List { all, json } => {
            // Read-only: `list` scans the research root directly, so it is
            // current without rewriting INDEX.md; `research reindex` repairs
            // the index after items are moved or removed by hand.
            let items = manager.list(all).await?;
            let rows: Vec<(String, String, String, String, String, String)> = items
                .into_iter()
                .map(|i| {
                    (
                        i.name.to_string(),
                        i.title,
                        i.topic,
                        i.status.as_str().to_string(),
                        i.created_at.to_rfc3339(),
                        i.modified_at.to_rfc3339(),
                    )
                })
                .collect();
            if json {
                cliprintln!("{}", codemason_research::render_list_output_json(&rows));
            } else {
                cliprint!("{}", codemason_research::render_list_output(&rows));
            }
        }
        ResearchCliCommand::Open { name } => {
            let item = manager.show(&name).await?;
            // The report may be dated (`RESEARCH-YYYY-MM-DD.md`) or the legacy
            // undated `RESEARCH.md`; resolve the one that actually exists.
            let path = codemason_research::ResearchIo::resolve_research_md(
                manager.root(),
                &item.name,
                item.created_at,
            )
            .await?;
            cliprintln!("{}", path.display());
        }
        ResearchCliCommand::Search { query, json } => {
            let hits = manager.search(&query, 25).await?;
            let json_rows: Vec<(String, String, String, String)> = hits
                .into_iter()
                .map(|h| (h.name, h.title, h.snippet, h.path.display().to_string()))
                .collect();
            if json {
                cliprintln!(
                    "{}",
                    codemason_research::render_search_output_json(&json_rows)
                );
            } else {
                let rows: Vec<(String, String, String)> = json_rows
                    .into_iter()
                    .map(|(name, title, snippet, _path)| (name, title, snippet))
                    .collect();
                cliprint!("{}", codemason_research::render_search_output(&rows));
            }
        }
        ResearchCliCommand::Show { name, json } => {
            let item = manager.show(&name).await?;
            let sources = codemason_research::show_source_rows(&item.sources);
            let render = if json {
                codemason_research::render_show_output_json
            } else {
                codemason_research::render_show_output
            };
            cliprintln!(
                "{}",
                render(
                    item.name.as_ref(),
                    &item.title,
                    &item.topic,
                    item.status.as_str(),
                    &item.created_at.to_rfc3339(),
                    &item.modified_at.to_rfc3339(),
                    &sources,
                )
                .trim_end()
            );
        }
        ResearchCliCommand::Delete { name, yes } => {
            if !yes {
                cliprint_err!("Are you sure you want to delete research/{name}? [y/N] ");
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                if !matches!(input.trim().to_lowercase().as_str(), "y" | "yes") {
                    cliprintln!("codemason-research: cancelled");
                    return Ok(());
                }
            }
            manager.delete(&name).await?;
            cliprintln!("codemason-research: deleted research/{name}");
        }
        ResearchCliCommand::Archive { name } => {
            manager.archive(&name).await?;
            cliprintln!("codemason-research: archived research/{name}");
        }
        ResearchCliCommand::Unarchive { name } => {
            manager.unarchive(&name).await?;
            cliprintln!("codemason-research: unarchived research/{name}");
        }
        ResearchCliCommand::Export {
            name,
            format,
            update,
        } => {
            let which = codemason_research::ExportWhich::newest(update);
            let path = codemason_research::export_item(&manager, &name, format, which).await?;
            cliprintln!(
                "codemason-research: exported research/{name} to {}",
                path.display()
            );
        }
        // The CLI has no `schedule` sub-command (clap never builds these): a
        // schedule is a job of the app, and fires only while the app or
        // `cdmn serve` is running.
        ResearchCliCommand::Ask { .. } => {
            anyhow::bail!(
                "research ask needs the app's selected model: use `/research ask` \
                 or the research viewer's Ask tab"
            );
        }
        ResearchCliCommand::Extract { .. } => {
            anyhow::bail!(
                "research extract needs the app's selected model: use `/research extract` \
                 or the research viewer's Table tab"
            );
        }
        ResearchCliCommand::Collection(_) | ResearchCliCommand::Move { .. } => {
            anyhow::bail!(
                "research collections are managed in the app: use `/research collection` \
                 or the Research List dialog"
            );
        }
        ResearchCliCommand::Plan { .. } => {
            anyhow::bail!(
                "plan review happens in the app: a CLI run has no plan gate and \
                 searches without pausing"
            );
        }
        ResearchCliCommand::Schedule { .. } | ResearchCliCommand::Unschedule { .. } => {
            anyhow::bail!(
                "research schedules are managed in the app: use `/research schedule` \
                 or the Research List dialog"
            );
        }
        command @ ResearchCliCommand::Create { .. } => {
            let argv: Vec<String> = std::env::args().collect();
            if spaced_clarify_value(&argv) {
                cliprintln_err!(
                    "codemason-research: `--clarify` takes no spaced value; write `--clarify=false`, `--no-clarify` or `--clarify`"
                );
                return Err(CliExit::usage().into());
            }
            let invocation = Some(record_cli_invocation(argv));
            if let Err(refusal) = command.recipe_options() {
                cliprintln_err!("codemason-research: {refusal}");
                return Err(CliExit::usage().into());
            }
            let Some(req) = create_run_request(command, invocation) else {
                return Err(CliExit::usage().into());
            };
            if let Some(refusal) = existing_item_refusal(manager.root(), &req.name) {
                cliprintln_err!("codemason-research: {refusal}");
                return Err(CliExit::failure().into());
            }
            let name = req.name.clone();
            let title = req.title.clone().unwrap_or_default();
            let config_arc = Some(Arc::clone(&startup_config));
            let config = codemason_research::build_session_config(&req, config_arc.as_deref());
            // Build a full research session backed by the default tool
            // registry so the CLI can capture web sources when a search API
            // key is available, as well as local in-project sources.
            let tool_registry = Arc::new(codemason_agent::tool::create_default_registry());
            let event_bus = Arc::new(EventBus::new(256));
            let storage = research_storage.clone();
            let cancel = cancel_on_ctrl_c();
            let session = codemason_agent::research_adapter::build_research_session(
                &tool_registry,
                manager.clone(),
                name.clone(),
                working_dir.clone(),
                event_bus,
                Some(storage),
                config_arc.clone(),
                Some(Arc::new(
                    codemason_agent::provider::create_default_registry(),
                )),
                active_model,
                Some(name.as_str()),
                config.web.max_queries,
            )
            .with_cancel(cancel.clone());
            let observer = CliObserver::new(json_events);
            let result = session.run(&name, &title, &config, observer.clone()).await;
            observer.report();
            match result {
                Ok(outcome) => {
                    let mut summary = format!(
                        "codemason-research: created research/{} ({} sources",
                        outcome.research_name,
                        outcome.sources.len()
                    );
                    if outcome.pdf_count > 0 {
                        summary.push_str(&format!(
                            ", {} PDF{}",
                            outcome.pdf_count,
                            if outcome.pdf_count == 1 { "" } else { "s" }
                        ));
                    }
                    if outcome.youtube_count > 0 {
                        summary.push_str(&format!(
                            ", {} YouTube video{}",
                            outcome.youtube_count,
                            if outcome.youtube_count == 1 { "" } else { "s" }
                        ));
                    }
                    summary.push(')');
                    summary.push_str(&codemason_research::provider_calls_suffix(
                        &outcome.provider_tool_calls,
                    ));
                    summary.push_str(&outcome.recipe_suffix());
                    cliprintln!("{summary}");
                }
                Err(codemason_research::ResearchError::NeedsClarification { question }) => {
                    cliprintln_err!("codemason-research: {}", question);
                    cliprint_err!("Answer: ");
                    let Some(answer) = read_answer_or_cancel(read_stdin_line, &cancel).await?
                    else {
                        cliprintln_err!("codemason-research: cancelled");
                        return Err(CliExit::failure().into());
                    };
                    let answer = answer.trim();
                    if answer.is_empty() {
                        cliprintln_err!("codemason-research: clarification cancelled");
                        return Err(CliExit::failure().into());
                    }
                    let mut req = req;
                    req.topic = format!("{} (clarification: {})", req.topic, answer);
                    let config =
                        codemason_research::build_session_config(&req, config_arc.as_deref());
                    let observer = CliObserver::new(json_events);
                    let result = session.run(&name, &title, &config, observer.clone()).await;
                    observer.report();
                    match result {
                        Ok(outcome) => {
                            let mut summary = format!(
                                "codemason-research: created research/{} ({} sources",
                                outcome.research_name,
                                outcome.sources.len()
                            );
                            if outcome.pdf_count > 0 {
                                summary.push_str(&format!(
                                    ", {} PDF{}",
                                    outcome.pdf_count,
                                    if outcome.pdf_count == 1 { "" } else { "s" }
                                ));
                            }
                            if outcome.youtube_count > 0 {
                                summary.push_str(&format!(
                                    ", {} YouTube video{}",
                                    outcome.youtube_count,
                                    if outcome.youtube_count == 1 { "" } else { "s" }
                                ));
                            }
                            summary.push(')');
                            summary.push_str(&codemason_research::provider_calls_suffix(
                                &outcome.provider_tool_calls,
                            ));
                            summary.push_str(&outcome.recipe_suffix());
                            cliprintln!("{summary}");
                        }
                        Err(e) => {
                            cliprintln_err!("codemason-research: {e}");
                            return Err(CliExit::failure().into());
                        }
                    }
                }
                Err(e) => {
                    cliprintln_err!("codemason-research: {e}");
                    return Err(CliExit::failure().into());
                }
            }
        }
        ResearchCliCommand::Continue { name, message } => {
            // Resume an in-progress research item. The manager adds the
            // follow-up message to the plan and marks the item InProgress;
            // then we re-run the session to gather and synthesize.
            match manager.continue_item(&name, message.as_deref()).await {
                Ok(state) => {
                    let topic = state.plan.topic.clone();
                    let (title, recorded) = match manager.show(&name).await {
                        Ok(item) => (item.title, item.invocation),
                        Err(_) => (name.clone(), None),
                    };
                    cliprintln_err!(
                        "codemason-research: resuming research/{} - topic: {}",
                        name,
                        topic
                    );
                    // Build and run the research session.
                    // The run keeps its recorded options (mode, depth, ...).
                    let req = codemason_research::ResearchRunRequest::for_continue(
                        &name,
                        &title,
                        &topic,
                        recorded.as_deref(),
                    );
                    // Apply `codemason.json` here too, as `create` does.
                    let config_arc = Some(Arc::clone(&startup_config));
                    let mut config =
                        codemason_research::build_session_config(&req, config_arc.as_deref());
                    // A run stopped after gathering picks up from its
                    // checkpoint instead of fetching again (R-21).
                    config.resume = true;
                    let tool_registry = Arc::new(codemason_agent::tool::create_default_registry());
                    let event_bus = Arc::new(EventBus::new(256));
                    let storage = research_storage.clone();
                    let session = codemason_agent::research_adapter::build_research_session(
                        &tool_registry,
                        manager.clone(),
                        name.clone(),
                        working_dir.clone(),
                        event_bus,
                        Some(storage),
                        config_arc.clone(),
                        Some(Arc::new(
                            codemason_agent::provider::create_default_registry(),
                        )),
                        active_model.clone(),
                        Some(name.as_str()),
                        config.web.max_queries,
                    )
                    .with_cancel(cancel_on_ctrl_c());
                    let observer = CliObserver::new(json_events);
                    let result = session.run(&name, &title, &config, observer.clone()).await;
                    observer.report();
                    match result {
                        Ok(outcome) => {
                            cliprintln!(
                                "codemason-research: continued research/{} ({} sources{})",
                                outcome.research_name,
                                outcome.sources.len(),
                                codemason_research::provider_calls_suffix(
                                    &outcome.provider_tool_calls
                                )
                            );
                        }
                        Err(e) => {
                            cliprintln_err!("codemason-research: {e}");
                            return Err(CliExit::failure().into());
                        }
                    }
                }
                Err(e) => {
                    cliprintln_err!("codemason-research: {e}");
                    return Err(CliExit::failure().into());
                }
            }
        }
        ResearchCliCommand::Update { name, track } => {
            // Replay the invocation recorded in the item's frontmatter and
            // overwrite RESEARCH.md (and the associated supporting files) with
            // a fresh run, or turn a report into a tracker.
            let item = match manager.show(&name).await {
                Ok(item) => item,
                Err(e) => {
                    cliprintln_err!("codemason-research: {e}");
                    return Err(CliExit::failure().into());
                }
            };
            let mut req = match codemason_research::ResearchRunRequest::for_update(
                manager.root(),
                &item,
                track.as_ref(),
            ) {
                Ok(req) => req,
                Err(e) => {
                    cliprintln_err!("codemason-research: {e}");
                    return Err(CliExit::failure().into());
                }
            };
            let command = req.invocation.as_deref().unwrap_or_default();
            cliprintln_err!("codemason-research: updating research/{name} - replaying: {command}");
            let config_arc = Some(Arc::clone(&startup_config));
            let config = codemason_research::build_session_config(&req, config_arc.as_deref());
            let tool_registry = Arc::new(codemason_agent::tool::create_default_registry());
            let event_bus = Arc::new(EventBus::new(256));
            let storage = research_storage.clone();
            let cancel = cancel_on_ctrl_c();
            let session = codemason_agent::research_adapter::build_research_session(
                &tool_registry,
                manager.clone(),
                name.clone(),
                working_dir.clone(),
                event_bus,
                Some(storage),
                config_arc.clone(),
                Some(Arc::new(
                    codemason_agent::provider::create_default_registry(),
                )),
                active_model,
                Some(name.as_str()),
                config.web.max_queries,
            )
            .with_cancel(cancel.clone());
            let observer = CliObserver::new(json_events);
            let result = session
                .run(&name, &item.title, &config, observer.clone())
                .await;
            observer.report();
            match result {
                Ok(outcome) => {
                    cliprintln!(
                        "codemason-research: updated research/{} ({} sources{}){}",
                        outcome.research_name,
                        outcome.sources.len(),
                        codemason_research::provider_calls_suffix(&outcome.provider_tool_calls),
                        outcome.recipe_suffix()
                    );
                }
                Err(codemason_research::ResearchError::NeedsClarification { question }) => {
                    cliprintln_err!("codemason-research: {}", question);
                    cliprint_err!("Answer: ");
                    let Some(answer) = read_answer_or_cancel(read_stdin_line, &cancel).await?
                    else {
                        cliprintln_err!("codemason-research: cancelled");
                        return Err(CliExit::failure().into());
                    };
                    let answer = answer.trim();
                    if answer.is_empty() {
                        cliprintln_err!("codemason-research: clarification cancelled");
                        return Err(CliExit::failure().into());
                    }
                    req.topic = format!("{} (clarification: {})", req.topic, answer);
                    let config =
                        codemason_research::build_session_config(&req, config_arc.as_deref());
                    let observer = CliObserver::new(json_events);
                    let result = session
                        .run(&name, &item.title, &config, observer.clone())
                        .await;
                    observer.report();
                    match result {
                        Ok(outcome) => {
                            cliprintln!(
                                "codemason-research: updated research/{} ({} sources{}){}",
                                outcome.research_name,
                                outcome.sources.len(),
                                codemason_research::provider_calls_suffix(
                                    &outcome.provider_tool_calls
                                ),
                                outcome.recipe_suffix()
                            );
                        }
                        Err(e) => {
                            cliprintln_err!("codemason-research: {e}");
                            return Err(CliExit::failure().into());
                        }
                    }
                }
                Err(e) => {
                    cliprintln_err!("codemason-research: {e}");
                    return Err(CliExit::failure().into());
                }
            }
        }
        ResearchCliCommand::Cluster { name, force } => {
            // Mirror the validation performed by the TUI slash-command so the
            // CLI path fails fast with the same clear diagnostics (FR-009,
            // FR-010, FR-011, FR-012).
            use codemason_research::{ResearchIo, ResearchName};
            let valid_name = match ResearchName::try_new(&name) {
                Ok(n) => n,
                Err(e) => {
                    cliprintln_err!("codemason-research: invalid research name `{name}`: {e}");
                    return Err(CliExit::usage().into());
                }
            };
            let item_dir = ResearchIo::item_dir(manager.root(), &valid_name);
            let sources_dir = ResearchIo::sources_dir(manager.root(), &valid_name);
            if !item_dir.exists() {
                cliprintln_err!(
                    "codemason-research: research folder `research/{name}` does not exist."
                );
                return Err(CliExit::failure().into());
            }
            if !sources_dir.exists() || !sources_dir.is_dir() {
                cliprintln_err!("codemason-research: `research/{name}/sources/` folder not found.");
                return Err(CliExit::failure().into());
            }
            let is_empty = match std::fs::read_dir(&sources_dir) {
                Ok(entries) => entries.count() == 0,
                Err(_) => true,
            };
            if is_empty {
                cliprintln_err!("codemason-research: `research/{name}/sources/` is empty.");
                return Err(CliExit::failure().into());
            }
            let concepts_path = ResearchIo::concepts_md_path(manager.root(), &valid_name);
            if concepts_path.exists() && !force {
                cliprintln_err!(
                    "codemason-research: `research/{name}/CONCEPTS.md` already exists. \
                     Re-run with --force to overwrite it."
                );
                return Err(CliExit::failure().into());
            } // T-003: read the captured source documents and enforce the active
            // model's context-window budget.
            let registry = codemason_agent::provider::create_default_registry();
            let context_window = codemason_research::resolve_context_window_tokens(
                active_model.as_ref().map(|m| m.provider_id.as_str()),
                active_model.as_ref().map(|m| m.model_id.as_str()),
                Some(&registry),
            )
            .unwrap_or(codemason_research::DEFAULT_CONTEXT_WINDOW_TOKENS);
            let payload = match codemason_research::build_cluster_payload(
                manager.root(),
                &valid_name,
                Some(context_window),
            )
            .await
            {
                Ok(p) => p,
                Err(e) => {
                    cliprintln_err!("codemason-research: failed to read sources for `{name}`: {e}");
                    return Err(CliExit::failure().into());
                }
            };
            cliprintln!(
                "codemason-research: cluster request accepted for `{name}` (force={force})."
            );
            cliprintln!(
                "codemason-research: read {} source file(s) (payload: {} / {} bytes, \
                   context window: {context_window} tokens, truncated: {}).",
                payload.files.len(),
                payload.total_bytes,
                payload.max_bytes,
                payload.truncated,
            );

            // T-005: dispatch the fixed concept-extraction prompt to the active
            // LLM and stream/await the response.
            let model_ref = match active_model {
                Some(m) => m,
                None => {
                    cliprintln_err!(
                        "codemason-research: no active model selected. Use --model or configure a default."
                    );
                    return Err(CliExit::failure().into());
                }
            };
            let prompt = codemason_research::build_concept_extraction_prompt(&payload);
            let reply = match codemason_agent::send_one_shot_reply(
                Arc::new(registry),
                None,
                model_ref,
                None,
                prompt,
                Some(4_096),
            )
            .await
            {
                Ok(reply) => reply,
                Err(e) => {
                    cliprintln_err!("codemason-research: LLM call failed for `{name}`: {e}");
                    return Err(CliExit::failure().into());
                }
            };
            if reply.is_cut_off() {
                let failure = codemason_research::keep_partial_concepts(
                    manager.root(),
                    &valid_name,
                    &reply.text,
                )
                .await;
                cliprintln_err!("codemason-research: `{name}`: {failure}");
                return Err(CliExit::failure().into());
            }
            let response = reply.text;
            cliprintln!("codemason-research: concept extraction completed for `{name}`.");
            let concepts_path =
                match codemason_research::write_concepts_md(manager.root(), &valid_name, &response)
                    .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        cliprintln_err!(
                            "codemason-research: failed to write CONCEPTS.md for `{name}`: {e}"
                        );
                        return Err(CliExit::failure().into());
                    }
                };
            cliprintln!(
                "codemason-research: wrote `{path}` ({size} bytes).",
                path = concepts_path.display(),
                size = response.len()
            );
        }
        ResearchCliCommand::Config => {
            // Effective values: an unset knob shows its built-in default.
            let research = codemason_research::effective_research_settings(&startup_config);
            cliprintln!("{}", serde_json::to_string_pretty(&research)?);
        }
        ResearchCliCommand::Reindex => {
            manager.refresh_index().await?;
            cliprintln!("Rebuilt research/INDEX.md and research/.index.json from disk.");
        }
        ResearchCliCommand::Deck {
            name,
            from,
            to,
            elements,
            include_old,
            out,
            force,
        } => {
            // FR-001: the CLI and the TUI drive the same orchestration entry
            // point, so the deck both write is byte-identical for one pair of
            // reports (FR-021).
            let options = codemason_research::deck::DeckRunOptions {
                from,
                to,
                elements,
                include_old,
                out,
                force,
            };
            // FR-023, FR-024: a wired provider/model lets the deck write the
            // finding paragraphs and rank the findings behind each implication.
            // With no model selected the manager's deterministic enrichment
            // produces both, so this is an enhancement, never a precondition.
            let deck_model =
                provider_registry
                    .as_ref()
                    .zip(active_model.as_ref())
                    .map(|(registry, model)| {
                        let api_key =
                            codemason_llm::provider::env_key::provider_env_key(&model.provider_id)
                                .or_else(|| {
                                    research_storage
                                        .get_provider_auth(&model.provider_id)
                                        .ok()
                                        .flatten()
                                });
                        let base_url = codemason_llm::provider::env_key::provider_env_base_url(
                            &model.provider_id,
                        );
                        std::sync::Arc::new(codemason_research::deck_enrich::LlmDeckModel::new(
                            std::sync::Arc::new(
                                codemason_research::analysis::LlmAnalysisEngine::new(
                                    registry.clone(),
                                    model.provider_id.clone(),
                                    model.model_id.clone(),
                                )
                                .with_api_key(api_key)
                                .with_base_url(base_url),
                            ),
                        ))
                            as std::sync::Arc<dyn codemason_research::deck_enrich::DeckModel>
                    });
            let outcome = {
                // FR-030: offer the deck to a connected MCP server that can
                // write presentation files. The CLI has no long-lived session
                // client, so one is built for this run from the configured MCP
                // servers, used, and torn down before the command returns. A
                // connection failure is not an error: the markdown deck is the
                // canonical artifact and is written either way.
                let deck_sink = connect_cli_deck_sink(&startup_config).await;
                let sink_ref = deck_sink
                    .as_ref()
                    .map(|sink| sink.as_ref() as &dyn codemason_research::deck_pptx::DeckSlideSink);
                // FR-031: a deck run reports each stage on stderr, so a run that
                // spends a model call per finding (or a round trip per slide) shows
                // progress instead of going quiet. Stderr keeps the machine-readable
                // JSON line on stdout untouched for a piped consumer.
                let progress = CliDeckProgress;
                manager
                    .deck_with_progress(
                        &name,
                        &options,
                        deck_model.as_deref(),
                        sink_ref,
                        Some(&progress),
                    )
                    .await?
            };
            // The machine-readable line first: a consumer piping the output can
            // read the counts without parsing the human summary below.
            cliprintln!(
                "{}",
                codemason_research::render_deck_event_json(&name, &outcome)
            );
            // FR-010: the counts are the written deck's own, so this summary can
            // never disagree with the file on disk. FR-013's no-change case says
            // so explicitly instead of reporting a deck full of zeroes.
            if outcome.no_changes {
                cliprintln!(
                    "codemason-research: wrote `{path}` for `{name}` ({from} to {to}): \
                     no changes detected between the two reports.",
                    path = outcome.path.display(),
                    from = outcome.pair.older_label(),
                    to = outcome.pair.newer_label(),
                );
            } else {
                cliprintln!(
                    "codemason-research: wrote `{path}` for `{name}` ({from} to {to}): \
                     NEW {new}, ADDED {added}, UPDATE {update}, OLD {old} - \
                     {changes} change(s) across {slides} element slide(s).",
                    path = outcome.path.display(),
                    from = outcome.pair.older_label(),
                    to = outcome.pair.newer_label(),
                    new = outcome.new_count,
                    added = outcome.added_count,
                    update = outcome.update_count,
                    old = outcome.old_count,
                    changes = outcome.change_count(),
                    slides = outcome.document.elements.len(),
                );
            }
            // FR-030: report the second artifact. An absent PowerPoint server
            // says nothing, so a run without one reads exactly as before; a
            // written file and a failed export are both worth a line.
            match &outcome.pptx {
                codemason_research::deck_pptx::DeckPptxOutcome::Unavailable => {}
                codemason_research::deck_pptx::DeckPptxOutcome::Written {
                    path,
                    slides,
                    provider,
                } => cliprintln!(
                    "codemason-research: wrote `{path}` ({slides} slides, via {provider}).",
                    path = path.display(),
                ),
                codemason_research::deck_pptx::DeckPptxOutcome::Failed { reason } => {
                    cliprintln_err!(
                        "codemason-research: PowerPoint export skipped: {reason} \
                     (the markdown deck is unaffected)."
                    )
                }
            }
        }
        // `research_cli_command` maps clap's parse, which has no `cancel`
        // verb (Ctrl-C stops a CLI run) and handles help and bad input
        // itself, so these never reach here (R-48).
        ResearchCliCommand::Help
        | ResearchCliCommand::Cancel { .. }
        | ResearchCliCommand::Invalid(_)
        | ResearchCliCommand::Unknown(_) => {
            cliprintln_err!("codemason-research: Try `cdmn research --help`.");
            return Err(CliExit::usage().into());
        }
    }
    Ok(())
}

/// Flag set for the `/new` scaffold surface (spec `newproj` T-012, FR-013).
///
/// Shared between the flattened `codemason new ...` invocation and the
/// `codemason new scaffold ...` subcommand spelling; the values are validated by
/// the same `project_scaffold::parse_flags` engine the TUI uses, so accepted
/// values and error messages cannot drift between the modes.
#[derive(clap::Args, Debug)]
pub struct ScaffoldArgs {
    /// Computer language to scaffold (required; e.g. rust, python, go, ts)
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,
    /// Type of application to scaffold (required; e.g. library, cmdline, tui, gui)
    #[arg(long = "type", value_name = "TYPE")]
    pub app_type: Option<String>,
    /// Optional framework stack to layer on the base layout (e.g. axum)
    #[arg(long, value_name = "STACK")]
    pub stack: Option<String>,
    /// Create a GitHub repository and push the initial commit
    #[arg(long, conflicts_with = "gitlab")]
    pub github: bool,
    /// Create a GitLab repository and push the initial commit
    #[arg(long)]
    pub gitlab: bool,
    /// Positional `help` word: `codemason new help` prints the scaffold usage
    /// page (slash parity, FR-012) instead of scaffolding
    #[arg(value_name = "HELP_WORD", num_args = 0..=1, hide = true)]
    pub help_word: Option<String>,
}

impl ScaffoldArgs {
    /// Convert the clap flag set into the token list `/new` would see after
    /// the verb (the engine parser's single source of truth).
    pub fn to_tokens(&self) -> Vec<String> {
        let mut argv: Vec<String> = Vec::new();
        if self.help_word.is_some() {
            argv.push("help".to_owned());
        }
        if let Some(lang) = &self.language {
            argv.push("--language".to_owned());
            argv.push(lang.clone());
        }
        if let Some(app_type) = &self.app_type {
            argv.push("--type".to_owned());
            argv.push(app_type.clone());
        }
        if let Some(stack) = &self.stack {
            argv.push("--stack".to_owned());
            argv.push(stack.clone());
        }
        if self.github {
            argv.push("--github".to_owned());
        }
        if self.gitlab {
            argv.push("--gitlab".to_owned());
        }
        argv
    }
}

/// Sub-commands for the `new` namespace: the redundant subcommand spelling
/// kept so `codemason new scaffold ...` also parses (the flattened form
/// `codemason new --language ...` is the documented surface).
#[derive(clap::Subcommand, Debug)]
pub enum NewCommands {
    /// Scaffold a new project in the current directory
    Scaffold(#[command(flatten)] ScaffoldArgs),
}

/// CLI parity handler for `/new` (spec `newproj` T-012, FR-013).
///
/// Reuses the same `codemason-tools-extended::project_scaffold` engine as the
/// TUI `/new` command: FR-002 empty-directory guard, FR-003 validation, the
/// FR-016 no-silent-overwrite emission, the FR-008 git + remote half, and the
/// FR-011 summary - printed to stdout instead of the TUI message window.
///
/// # Errors
///
/// Returns an error when the current directory cannot be read; flag
/// validation, guard, and emission failures are printed as diagnostics with
/// process exits instead (matching the `codemason-research` CLI precedent).
pub fn handle_new_command(command: NewCommands) -> Result<()> {
    let NewCommands::Scaffold(scaffold) = command;
    let argv = scaffold.to_tokens();
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    handle_new_tokens(&argv)
}

/// Execute an already-tokenised `/new` argument list.
///
/// Shared tail of [`handle_new_command`] and [`handle_new_prompt`]:
/// validation, guard, emission, git, remote, and the FR-011 summary.
fn handle_new_tokens(tokens: &[&str]) -> Result<()> {
    use codemason_tools_extended::project_scaffold::parse_flags;

    let parsed = match parse_flags(tokens) {
        Ok(request) => request,
        Err(err) => {
            cliprintln_err!("codemason new: {err}");
            cliprintln_err!();
            cliprint_err!("{}", new_usage_message());
            return Err(CliExit::usage().into());
        }
    };
    if parsed.is_help() {
        cliprint!("{}", new_usage_message());
        return Ok(());
    }
    run_new_scaffold(&parsed)
}

/// Run the scaffold pipeline for a validated [`ScaffoldRequest`].
///
/// Mirrors the TUI `newproj::run_scaffold` flow: FR-002 guard, the shared
/// [`plan_and_emit`](codemason_tools_extended::project_scaffold::plan_and_emit)
/// engine pipeline (FR-004/FR-005/FR-006/FR-007/FR-016/FR-019), the FR-008
/// local git + remote half, and the FR-011 summary on stdout.
///
/// [`ScaffoldRequest`]: codemason_tools_extended::project_scaffold::flags::ScaffoldRequest
fn run_new_scaffold(
    request: &codemason_tools_extended::project_scaffold::ScaffoldRequest,
) -> Result<()> {
    use codemason_tools_extended::project_scaffold::{
        HostingTarget, RemoteStatus, enforce_empty_directory_guard, init_and_commit,
        init_github_remote_with_token, init_gitlab_remote, load_github_token, plan_and_emit,
        recipe_for,
    };

    let cwd = std::env::current_dir().map_err(|e| anyhow::anyhow!("cannot read cwd: {e}"))?;

    // FR-002: refuse non-empty targets before any filesystem writes.
    if let Err(err) = enforce_empty_directory_guard(&cwd) {
        cliprintln_err!("codemason new: {err}");
        return Err(CliExit::failure().into());
    }

    let slug = cwd
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "new-project".to_owned());

    let Some(recipe) = recipe_for(request.language()) else {
        cliprintln_err!("codemason new: internal: no scaffold recipe for the selected language");
        return Err(CliExit::usage().into());
    };

    // FR-004 + FR-005 + FR-006 + FR-007 + FR-016 + FR-019 planning and
    // emission through the shared engine pipeline.
    let generated_at_utc = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (mut summary, stack_note) =
        match plan_and_emit(&cwd, request, &slug, recipe, &generated_at_utc) {
            Ok(result) => result,
            Err(err) => {
                cliprintln_err!("codemason new: {err}");
                return Err(CliExit::failure().into());
            }
        };

    // FR-008 local half: git init + initial commit, then the remote half
    // when a hosting flag was supplied. Failures are contained (FR-010):
    // the summary reports the failed step while the local scaffold stays
    // intact.
    let git_outcome = init_and_commit(&cwd, "Initial scaffold");
    let remote_status = match request.hosting() {
        None => RemoteStatus::None,
        Some(HostingTarget::GitHub) => {
            // Use the remote-init entry point directly (rather than the
            // `reqwest::blocking` wrapper in `remote.rs`) so the `/new` CLI
            // scaffold can run under the main tokio runtime: the blocking
            // client spawns its own runtime, which panics when the runtime is
            // dropped from an async context. `reqwest::blocking` inside a
            // `spawn_blocking` worker has no ambient runtime, so it is safe.
            let base_url = "https://api.github.com";
            let token = load_github_token();
            let root = cwd.clone();
            let repo_name = slug.clone();
            match tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async move {
                    tokio::task::spawn_blocking(move || {
                        init_github_remote_with_token(
                            base_url,
                            token.as_deref(),
                            &root,
                            &repo_name,
                            true,
                        )
                    })
                    .await
                })
            }) {
                Ok(Ok(report)) => RemoteStatus::Created { url: report.url },
                Ok(Err(failure)) => RemoteStatus::Failed {
                    step: failure.step.as_str().to_owned(),
                    message: failure.message,
                },
                Err(join_err) => RemoteStatus::Failed {
                    step: "github repo create".to_owned(),
                    message: format!("GitHub remote-init worker failed: {join_err}"),
                },
            }
        }
        Some(HostingTarget::GitLab) => match init_gitlab_remote(&cwd, &slug, true) {
            Ok(report) => RemoteStatus::Created { url: report.url },
            Err(failure) => RemoteStatus::Failed {
                step: failure.step.as_str().to_owned(),
                message: failure.message,
            },
        },
    };
    summary.git = Some(git_outcome);
    summary.remote = remote_status;

    cliprint!("codemason new: {}", summary.render());
    cliprint!("{stack_note}");
    Ok(())
}

/// Dispatch a `codemason run "/new ..."` prompt (spec `newproj` T-012, FR-013).
///
/// `args` is everything after the `/new` verb (leading whitespace already
/// trimmed; may be empty for bare `/new`). Parsing and execution are
/// delegated to [`handle_new_tokens`] so both CLI surfaces behave
/// identically.
///
/// # Errors
///
/// See [`handle_new_command`].
pub fn handle_new_prompt(args: &str) -> Result<()> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    handle_new_tokens(&tokens)
}

/// Build the FR-012/FR-018 usage/help message for the CLI surface.
///
/// The body (purpose, per-argument docs, registry-derived accepted values,
/// worked examples) comes from the shared engine renderer
/// (`render_detailed_help`, NFR-001); the usage lines and example
/// invocations are the `codemason new` binary surface spellings.
fn new_usage_message() -> String {
    use codemason_tools_extended::project_scaffold::render_detailed_help;

    render_detailed_help(
        "\x20 codemason new --language <lang> --type <type> [--stack <name>] [--github | --gitlab]\n\
         \x20 codemason run \"/new <same flags>\"\n\
         \n\
         Equivalent slash command: /new <same flags>",
        "\x20 codemason new --language rust --type cmdline",
        "\x20 codemason new --language python --type library --gitlab",
    )
}

// ---------------------------------------------------------------------------
// `codemason spec govcreate` CLI parity (spec `govdoc` T-015, FR-020)
// ---------------------------------------------------------------------------

/// Typed clap argument set for `codemason spec govcreate ...`.
///
/// [`GovCreateArgs::to_token_string`] rebuilds the exact token list the TUI
/// `/spec govcreate` slash command would receive, so both surfaces share the
/// single [`codemason_specs::SpecCommand::parse`] parser and cannot drift
/// (FR-020, same pattern as [`ScaffoldArgs::to_tokens`]).
#[derive(clap::Args, Debug)]
pub struct GovCreateArgs {
    /// Spec identifier (validated with the existing spec-ID rules)
    #[arg(value_name = "SPECID")]
    pub spec_id: Option<String>,
    /// Architecture source: an http(s) URL or a local file/folder path
    #[arg(value_name = "CONTENT_REF")]
    pub content_ref: Option<String>,
    /// Directory in which the project is scaffolded (created if missing)
    #[arg(value_name = "TARGET_FOLDER")]
    pub target_folder: Option<String>,
    /// Computer language to scaffold (required; e.g. rust, python, go, ts)
    #[arg(long, value_name = "LANG")]
    pub language: Option<String>,
    /// Type of application to scaffold (required; e.g. library, cmdline, tui, gui)
    #[arg(long = "type", value_name = "TYPE")]
    pub app_type: Option<String>,
    /// Optional framework stack to layer on the base layout (e.g. axum)
    #[arg(long, value_name = "STACK")]
    pub stack: Option<String>,
    /// Create a GitHub repository and push the initial commit
    #[arg(long, conflicts_with = "gitlab")]
    pub github: bool,
    /// Create a GitLab repository and push the initial commit
    #[arg(long)]
    pub gitlab: bool,
    /// Overwrite an existing spec at `<target-folder>/specs/<specid>/`
    #[arg(long)]
    pub force: bool,
}

impl GovCreateArgs {
    /// Rebuild the token list `/spec govcreate` would see after the verb.
    ///
    /// The shared TUI tokenizer treats an unquoted token as one
    /// whitespace-free token; clap positionals arrive pre-split, so each
    /// value is emitted verbatim.
    pub fn to_token_string(&self) -> String {
        let mut tokens: Vec<String> = Vec::new();
        if let Some(spec_id) = &self.spec_id {
            tokens.push(spec_id.clone());
        }
        if let Some(content_ref) = &self.content_ref {
            tokens.push(content_ref.clone());
        }
        if let Some(target_folder) = &self.target_folder {
            tokens.push(target_folder.clone());
        }
        if let Some(lang) = &self.language {
            tokens.push("--language".to_owned());
            tokens.push(lang.clone());
        }
        if let Some(app_type) = &self.app_type {
            tokens.push("--type".to_owned());
            tokens.push(app_type.clone());
        }
        if let Some(stack) = &self.stack {
            tokens.push("--stack".to_owned());
            tokens.push(stack.clone());
        }
        if self.github {
            tokens.push("--github".to_owned());
        }
        if self.gitlab {
            tokens.push("--gitlab".to_owned());
        }
        if self.force {
            tokens.push("--force".to_owned());
        }
        tokens.join(" ")
    }
}

/// Sub-commands for the `spec` namespace (FR-020 CLI parity).
#[derive(clap::Subcommand, Debug)]
pub enum SpecCommands {
    /// Create a project from a system architecture document (URL or local
    /// file/folder): acquire the content, extract the architecture structure,
    /// author the spec, and scaffold the project
    #[command(name = "govcreate")]
    GovCreate(#[command(flatten)] GovCreateArgs),
    /// Show a spec's status and allowed transitions, or move it to a new
    /// status (recorded in the spec's audit trail; the configured SDD gates
    /// apply, as for `/spec status` in the TUI)
    Status {
        /// Spec identifier, e.g. `001-auth`
        #[arg(value_name = "SPEC_ID")]
        spec_id: String,
        /// New status: draft, in_review, approved, in_progress, implemented,
        /// verified or archived; omit to show the current status
        #[arg(value_name = "STATUS")]
        status: Option<String>,
    },
}

/// Run `codemason spec status <id> [<status>]` against `<cwd>/specs`.
///
/// Prints the current status and allowed transitions, or performs the
/// transition with the actor `cli`. The SDD gates come from `sdd`, the
/// startup configuration (honouring `--config`), as for the TUI.
///
/// # Errors
///
/// Returns a [`CliExit::failure`] after printing the reason when the spec id
/// is invalid, the spec cannot be read, the status is unknown, or the
/// transition is refused.
pub async fn handle_spec_status_command(
    cwd: &std::path::Path,
    spec_id: &str,
    new_status: Option<&str>,
    sdd: &codemason_config::SddConfig,
) -> anyhow::Result<()> {
    let flags = codemason_specs::SddFlags::from_bools(
        sdd.clarification_markers,
        sdd.quality_checklists,
        sdd.consistency_checks,
        sdd.phase_minus_one_gates,
        sdd.constitution,
        sdd.feedback_loop,
    );
    let mgr = codemason_specs::SpecManager::new(cwd.join("specs"));
    match mgr.status_command(spec_id, new_status, "cli", &flags).await {
        Ok(codemason_specs::StatusOutcome::Current {
            id,
            status,
            allowed,
        }) => {
            let allowed: Vec<&str> = allowed.iter().map(|s| s.as_str()).collect();
            cliprintln!("{id}: {}", status.as_str());
            cliprintln!(
                "allowed transitions: {}",
                if allowed.is_empty() {
                    "none".to_string()
                } else {
                    allowed.join(", ")
                }
            );
            Ok(())
        }
        Ok(codemason_specs::StatusOutcome::Transitioned { id, from, to }) => {
            cliprintln!("{id}: {} -> {}", from.as_str(), to.as_str());
            Ok(())
        }
        Err(e) => {
            cliprintln_err!("codemason spec status: {e}");
            Err(CliExit::failure().into())
        }
    }
}

/// Production [`GovCreateStages`] wiring for the CLI parity surface.
///
/// Identical stage behaviour to the TUI dispatch (`TuiGovCreateStages` in the
/// TUI crate): acquisition delegates to the shared `archdoc` helpers, the
/// extraction and authoring stages drive the configured model through
/// [`codemason_agent::send_one_shot_reply`], and the spec write delegates to
/// [`codemason_specs::SpecCommand::write_govcreate_spec`]. Auth resolution comes
/// from `send_one_shot` (environment variables fall back to stored
/// credentials), unlike the TUI's db-only reader.
///
/// [`GovCreateStages`]: codemason_tools_extended::archdoc::govcreate_run::GovCreateStages
struct CliGovCreateStages {
    registry: std::sync::Arc<codemason_agent::provider::ProviderRegistry>,
    storage: std::sync::Arc<codemason_agent::storage::Storage>,
    model_ref: codemason_agent::agent::ModelRef,
}

impl CliGovCreateStages {
    /// One-shot completion against the resolved provider/model.
    async fn complete(&self, system: &str, user: &str) -> Result<codemason_agent::OneShotReply> {
        codemason_agent::send_one_shot_reply(
            std::sync::Arc::clone(&self.registry),
            Some(std::sync::Arc::clone(&self.storage)),
            self.model_ref.clone(),
            Some(system.to_owned()),
            user.to_owned(),
            None,
        )
        .await
    }
}

impl codemason_tools_extended::archdoc::GovCreateStages for CliGovCreateStages {
    async fn acquire(
        &self,
        reference: &codemason_tools_extended::archdoc::ContentRef,
    ) -> Result<
        codemason_tools_extended::archdoc::GatheredCorpus,
        codemason_tools_extended::archdoc::GovCreateRunError,
    > {
        use codemason_tools_extended::archdoc::{
            AcquisitionBudget, ContentRef, GovCreateRunError, LocalAcquisitionBudget,
            acquire_local, acquire_url,
        };
        match reference {
            ContentRef::Url(url) => acquire_url(url, &AcquisitionBudget::default())
                .await
                .map_err(|e| GovCreateRunError::Acquire(e.to_string())),
            ContentRef::Local(path) => {
                // The walk + per-file extraction is blocking I/O; offload so
                // the CLI runtime's worker is not stalled.
                let path = path.clone();
                let budget = LocalAcquisitionBudget::default();
                tokio::task::spawn_blocking(move || acquire_local(&path, &budget))
                    .await
                    .map_err(|e| GovCreateRunError::Acquire(e.to_string()))
            }
        }
    }

    async fn extract(
        &self,
        corpus: &codemason_tools_extended::archdoc::GatheredCorpus,
    ) -> Result<
        codemason_tools_extended::archdoc::ArchitectureStructure,
        codemason_tools_extended::archdoc::GovCreateRunError,
    > {
        use codemason_tools_extended::archdoc::{
            GovCreateRunError, build_arch_extraction_prompt, fallback_structure,
            parse_architecture_response,
        };
        let prompt = build_arch_extraction_prompt(corpus);
        let response = self
            .complete(
                "You are a software architect reading architecture documentation.",
                &prompt,
            )
            .await
            .map_err(|e| GovCreateRunError::Extract(e.to_string()))?;
        // FR-007 fallback: an unparseable model output degrades to the
        // deterministic mechanical structure - extraction never aborts a
        // non-empty corpus.
        // The same for one that was cut off, which can parse and lack parts.
        let parsed = response
            .into_complete()
            .inspect_err(|e| tracing::warn!(error = %e, "govcreate: using the fallback structure"))
            .ok()
            .and_then(|text| parse_architecture_response(&text));
        Ok(parsed.unwrap_or_else(|| fallback_structure(corpus)))
    }

    async fn author(
        &self,
        structure: &codemason_tools_extended::archdoc::ArchitectureStructure,
        run: &codemason_tools_extended::archdoc::GovCreateRun,
    ) -> Result<
        codemason_tools_extended::archdoc::AuthoredSpec,
        codemason_tools_extended::archdoc::GovCreateRunError,
    > {
        use codemason_tools_extended::archdoc::{AuthoredSpec, GovCreateRunError};

        let prompt = codemason_specs::SpecCommand::build_govcreate_prompt(
            &run.spec_id,
            structure,
            &run.content_ref,
            run.target_folder.to_string_lossy().as_ref(),
            &run.scaffold,
        );
        let body = self
            .complete("You are an expert specification writer.", &prompt)
            .await
            .and_then(codemason_agent::OneShotReply::into_complete)
            .map_err(|e| GovCreateRunError::Author(e.to_string()))?;
        // The splitter is shared with the TUI slash surface so both produce
        // the same sections from the same response.
        let (spec_md, plan_md, testplan_md) =
            codemason_tools_extended::archdoc::split_authored_sections(&body);
        Ok(AuthoredSpec {
            spec_md,
            plan_md,
            testplan_md,
        })
    }

    async fn write_spec(
        &self,
        run: &codemason_tools_extended::archdoc::GovCreateRun,
        authored: &codemason_tools_extended::archdoc::AuthoredSpec,
    ) -> Result<(), codemason_tools_extended::archdoc::GovCreateRunError> {
        codemason_specs::SpecCommand::write_govcreate_spec(
            &run.target_folder,
            &run.invoking_root,
            &run.spec_id,
            &authored.spec_md,
            &authored.plan_md,
            &authored.testplan_md,
            run.force,
        )
        .await
        .map(|_| ())
        .map_err(|e| codemason_tools_extended::archdoc::GovCreateRunError::Write(e.to_string()))
    }
}

/// Execute one tokenised `spec govcreate` invocation (FR-020).
///
/// `tokens` is the exact argument tail the TUI slash command receives after
/// the verb (produced from typed CLI flags by [`GovCreateArgs::to_token_string`]);
/// parsing is delegated to [`codemason_specs::SpecCommand::parse`] so the slash
/// and CLI surfaces share one parser and one usage text. Progress renders to
/// stdout as the runner's FR-015 events stream in; the terminal report is the
/// same NFR-005 block the TUI renders. Exit codes: 0 success, 1
/// guard/acquisition/stage failure (FR-013/FR-014), 2 usage error (FR-003).
///
/// # Errors
///
/// Returns an error only for infrastructure failures outside the runner's
/// contained-failure contract (e.g. reading the current directory).
pub async fn handle_govcreate_command(
    tokens: &str,
    model_ref: codemason_agent::agent::ModelRef,
    provider_registry: std::sync::Arc<codemason_agent::provider::ProviderRegistry>,
    storage: std::sync::Arc<codemason_agent::storage::Storage>,
    invoking_root: std::path::PathBuf,
) -> Result<()> {
    use codemason_specs::SpecCommand;
    use codemason_tools_extended::archdoc::{
        CancellationToken, GovCreateRun, run_govcreate_with_progress,
    };

    match SpecCommand::parse(&format!("govcreate {tokens}")) {
        SpecCommand::GovCreate {
            spec_id,
            content_ref,
            target_folder,
            scaffold,
            force,
        } => {
            let run = GovCreateRun {
                spec_id,
                content_ref,
                target_folder: std::path::PathBuf::from(&target_folder),
                scaffold,
                force,
                invoking_root,
            };
            let stages = CliGovCreateStages {
                registry: provider_registry,
                storage,
                model_ref,
            };
            let cancel = CancellationToken::none();
            let mut sink = |event: codemason_tools_extended::archdoc::GovCreateProgress| {
                cliprintln!("{}", event.render());
            };
            let report = run_govcreate_with_progress(&run, &stages, &cancel, &mut sink).await;
            cliprintln!("From: /spec govcreate\n\n{}", report.render());
            if !report.succeeded() {
                return Err(CliExit::failure().into());
            }
            Ok(())
        }
        SpecCommand::GovCreateUsage(reason) => {
            cliprintln_err!("codemason spec govcreate: {reason}");
            cliprintln_err!();
            cliprint_err!(
                "{}",
                govcreate_usage_message().replace("/spec govcreate", "codemason spec govcreate")
            );
            Err(CliExit::usage().into())
        }
        _ => {
            // `SpecCommand::Unknown("govcreate")`: missing positionals (FR-003).
            cliprint_err!(
                "{}",
                govcreate_usage_message().replace("/spec govcreate", "codemason spec govcreate")
            );
            Err(CliExit::usage().into())
        }
    }
}

/// Handle `codemason automation <args...>` (spec `openhands` T-016; FR-018).
///
/// The CLI parity surface of the `/automation` slash family:
///
/// - `codemason automation list` - list configured automations with trigger,
///   backend, and the due time stored by the app or server that runs them.
/// - `codemason automation runs <id>` - print an automation's run history.
/// - `codemason automation run <id>` - run an automation in `working_dir` and
///   wait for its end: its reply goes to stdout, the reason of a failure to
///   stderr.
/// - `codemason automation help` - usage.
///
/// `automation` is the block of the configuration `main` loaded (from
/// `--config <file>` when given), never reloaded from disk.
///
/// # Errors
///
/// Returns a [`CliExit`]: 2 for a malformed invocation or an unknown id, 1 for
/// a run that did not succeed or could not start. Returns a storage error when
/// the list or the history cannot be read.
pub async fn handle_automation_command(
    args: &[String],
    processor: std::sync::Arc<SessionProcessor>,
    automation: codemason_config::AutomationConfig,
    working_dir: std::path::PathBuf,
) -> Result<()> {
    // Never started: this process only looks, or does the one run it is asked for.
    let engine = JobEngine::new(
        std::sync::Arc::clone(&processor),
        ConfigSource::Fixed(automation),
        working_dir.clone(),
    );
    let joined = args.join(" ");
    let text = joined.trim();
    let mut parts = text.split_whitespace();
    let sub = parts.next().unwrap_or("").to_lowercase();
    let rest: Vec<&str> = parts.collect();

    match sub.as_str() {
        "help" | "--help" | "-h" => {
            cliprintln!("{}", automation_usage());
            Ok(())
        }
        "runs" => {
            let Some(id) = rest.first() else {
                cliprintln_err!("codemason automation runs: missing automation id");
                return Err(CliExit::usage().into());
            };
            let runs = engine.list_runs(id, 50).await?;
            if runs.is_empty() {
                cliprintln!("No run history for `{id}`.");
                return Ok(());
            }
            cliprintln!("Run history for `{id}` ({}):", runs.len());
            cliprintln!();
            cliprintln!(
                "{:<38} {:<9} {:<10} {:<8} {:<35} REASON",
                "RUN",
                "TRIGGER",
                "OUTCOME",
                "BACKEND",
                "STARTED"
            );
            for run in &runs {
                cliprintln!(
                    "{:<38} {:<9} {:<10} {:<8} {:<35} {}",
                    run.id,
                    run.trigger.as_str(),
                    run.outcome.map_or("running", |o| o.as_str()),
                    run.backend,
                    run.started_at.to_rfc3339(),
                    run.detail.as_deref().map_or("-".to_string(), one_line),
                );
            }
            Ok(())
        }
        "run" => {
            let Some(id) = rest.first() else {
                cliprintln_err!("codemason automation run: missing automation id");
                return Err(CliExit::usage().into());
            };
            let exit = run_automation(&engine, id, &working_dir).await;
            // The MCP servers of this process would outlive it.
            if tokio::time::timeout(MCP_SHUTDOWN_TIMEOUT, processor.shutdown_mcp())
                .await
                .is_err()
            {
                tracing::warn!("MCP servers did not stop in time; exiting anyway");
            }
            exit.map_or(Ok(()), |exit| Err(exit.into()))
        }
        "" | "list" => {
            let jobs = engine.jobs().await?;
            if jobs.is_empty() {
                cliprintln!(
                    "No automations configured under the `automation` block in codemason.json."
                );
                return Ok(());
            }
            cliprintln!(
                "Configured automations ({}), service {}:",
                jobs.len(),
                if engine.config().is_enabled() {
                    "on"
                } else {
                    "off"
                }
            );
            cliprintln!();
            cliprintln!(
                "{:<20} {:<9} {:<16} {:<8} NEXT DUE",
                "ID",
                "TRIGGER",
                "SCHEDULE",
                "BACKEND"
            );
            for job in &jobs {
                let def = &job.definition;
                let next_due = job
                    .upcoming()
                    .map_or("-".to_string(), |due| due.to_rfc3339());
                cliprintln!(
                    "{:<20} {:<9} {:<16} {:<8} {}",
                    def.id,
                    def.trigger.label(),
                    def.trigger.schedule().unwrap_or("-"),
                    def.backend_label(),
                    next_due,
                );
            }
            Ok(())
        }
        other => {
            cliprintln_err!("codemason automation: unknown subcommand `{other}`");
            cliprintln_err!();
            cliprint_err!("{}", automation_usage());
            Err(CliExit::usage().into())
        }
    }
}

/// Runs automation `id` in `folder` and prints its reply, or on stderr why there
/// is none. Returns the exit code, or `None` for success.
async fn run_automation(
    engine: &std::sync::Arc<JobEngine>,
    id: &str,
    folder: &std::path::Path,
) -> Option<CliExit> {
    let (reason, exit) = match engine.run_to_end(id, folder).await {
        Ok(FinishedRun {
            reply: Some(reply), ..
        }) => {
            cliprintln!("{}", sanitize_terminal(&reply));
            return None;
        }
        Ok(FinishedRun { run, reply: None }) => {
            let outcome = run.outcome.map_or("unfinished", |outcome| outcome.as_str());
            let reason = run.detail.unwrap_or_else(|| "no reason given".to_string());
            let reason = format!("run {} of `{id}` ended as {outcome}: {reason}", run.id);
            (reason, CliExit::failure())
        }
        Err(StartError::Disabled) => (
            "the automation service is disabled".to_string(),
            CliExit::failure(),
        ),
        Err(StartError::UnknownJob(id)) => {
            (format!("no enabled automation `{id}`"), CliExit::usage())
        }
        Err(e @ StartError::AlreadyRunning(_)) => (e.to_string(), CliExit::failure()),
        Err(e @ StartError::Refused(_)) => (e.to_string(), CliExit::failure()),
        Err(StartError::Storage(e)) => (format!("{e:#}"), CliExit::failure()),
    };
    let reason = sanitize_terminal(&reason);
    cliprintln_err!("codemason automation run: {reason}");
    Some(exit)
}

/// `text` without control characters and line breaks, for a cell of a table.
fn one_line(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    sanitize_terminal(&words.join(" ")).into_owned()
}

/// The usage block for `codemason automation`, mirroring the `/automation help`
/// wording so the two surfaces stay in step.
fn automation_usage() -> String {
    let mut out = String::from(
        "codemason automation - automation service\n\n\
         Usage:\n\
         \x20 codemason automation list                List configured automations\n\
         \x20 codemason automation runs <id>           Show an automation's run history\n\
         \x20 codemason automation run <id>            Run an automation and print its reply\n\
         \x20 codemason automation help                Show this help\n\n\
         Automations are declared under the `automation` block in codemason.json.\n",
    );
    out.push('\n');
    out
}

/// The shared govcreate usage block, minus the TUI `From:` header line so the
/// CLI surface prints plain usage text (NFR-005 keeps the body identical).
fn govcreate_usage_message() -> String {
    let body = codemason_specs::SpecCommand::build_govcreate_help_message()
        .lines()
        .skip(2)
        .collect::<Vec<_>>()
        .join("\n");
    format!("{body}\n")
}

#[cfg(test)]
#[path = "../tests/inline/cli_tests.rs"]
mod tests;
