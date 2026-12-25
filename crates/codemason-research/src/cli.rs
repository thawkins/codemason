//! Research sub-command CLI parser and rendering helpers.
//!
//! This module implements the `codemason research` command surface:
//!
//! - `ResearchCliCommand` - a lightweight clap-free parser that maps the
//!   `codemason research <verb> [args]` shell syntax into a structured command.
//! - `render_*` helpers that turn research items, search results, and session
//!   events into the JSON/terminal formats consumed by the TUI and scripts.
//!
//! The parser is intentionally hand-written rather than using `clap` directly
//! so the same command grammar can be reused by the TUI slash command parser
//! without pulling in heavy CLI machinery.

use crate::deck::DeckElement;
use crate::recipe::ResearchKind;
use crate::run_config::{Depth, ResearchMode, Tier};

/// What `/research collection` does (gap G6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionAction {
    /// List the collections.
    List,
    /// Show one collection.
    Show {
        /// The collection's name.
        name: String,
    },
    /// Create (or replace) a collection with these instructions.
    Create {
        /// The collection's name.
        name: String,
        /// Every word after the name.
        instructions: String,
    },
    /// Delete a collection; its items keep their `collection:` field.
    Delete {
        /// The collection's name.
        name: String,
    },
}

/// What `update --type track` takes: how to turn a report into a tracker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackFrom {
    /// `--property <text>` (repeatable): what to watch.
    pub properties: Vec<String>,
    /// `--no-review` - do not pause to review what to watch.
    pub no_review: bool,
}

/// Parsed `codemason research` sub-command.
///
/// Each variant corresponds to one user-facing verb. Fields use plain
/// `Option<String>` and `Option<u32>` rather than strongly-typed enums so
/// invalid values can be reported with the exact flag that produced them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum ResearchCliCommand {
    /// `codemason research create <name> [topic] [flags]`
    Create {
        /// URL-safe research item name (required).
        name: String,
        /// Free-form topic derived from trailing positional arguments.
        topic: String,
        /// `--from-url <URL>` seed pages.
        from_urls: Vec<String>,
        /// `--from-file <PATH>` seed documents.
        from_files: Vec<String>,
        /// Optional FR-010 `--iterations N` override.
        iterations: Option<u32>,
        /// Optional FR-011 `--depth shallow|standard|deep`.
        depth: Option<String>,
        /// Optional FR-001 `--tier light|full|dissertation`.
        tier: Option<String>,
        /// Optional FR-013 `--chapter-count N`: the number of chapters a
        /// `--tier dissertation` run partitions its topic into. Ignored by the
        /// other tiers.
        chapter_count: Option<usize>,
        /// Optional FR-001 `--mode tiered|supervisor|competitive` (specs/opendeepresearch).
        mode: Option<String>,
        /// `--summarization-model <provider:model>` - lightweight model used
        /// to summarize each fetched webpage before synthesis and vault storage
        /// (FR-002, FR-010). When omitted the configured default model is used.
        summarization_model: Option<String>,
        /// `--research-model <provider:model>` - model used by research agents /
        /// sub-topic workers (FR-013). When omitted the configured default model
        /// is used.
        research_model: Option<String>,
        /// `--compression-model <provider:model>` - model used to compress or
        /// summarize intermediate findings (FR-013). When omitted the configured
        /// default model is used.
        compression_model: Option<String>,
        /// `--final-report-model <provider:model>` - model used to write the final
        /// report (FR-013). When omitted the configured default model is used.
        final_report_model: Option<String>,
        /// `--max-concurrent-research-units N` - maximum parallel researcher agents
        /// in supervisor/competitive modes (FR-007, FR-012). When omitted the
        /// configured default or the crate-level default is used.
        max_concurrent_research_units: Option<usize>,
        /// `--clarify` / `--no-clarify` - ask a single clarifying question
        /// before web searches when the topic is ambiguous (FR-005, FR-017).
        /// Defaults to disabled; use `--clarify` to enable.
        clarify: Option<bool>,
        /// Optional FR-012 `--format <artifact>`.
        format: Option<String>,
        /// Optional FR-019 `--sources-dir <path>`.
        sources_dir: Option<String>,
        /// Optional FR-020 `--template <name>`.
        template: Option<String>,
        /// `--fetch-concurrently N` - override the maximum number of candidate
        /// pages fetched in parallel during the web-gathering phase. The
        /// default is `codemason_research::DEFAULT_FETCH_CONCURRENCY` (10); `0`
        /// is clamped up to `1`. Larger values reduce wall-clock latency when
        /// a search returns many hits, at the cost of more in-flight HTTP
        /// connections.
        fetch_concurrency: Option<usize>,
        /// `--local-concurrently N` - override the maximum number of local
        /// candidate scoring/spec-scan tasks that run in parallel. The
        /// default is `codemason_research::DEFAULT_LOCAL_CONCURRENCY` (8); `0`
        /// is clamped up to `1`. Larger values reduce wall-clock latency on
        /// large projects at the cost of more in-flight file handles.
        local_concurrency: Option<usize>,
        /// `--use-local` - enable the local-file scanning phase.
        use_local: bool,
        /// `--use-specs` - enable the prior-spec cross-reference phase.
        use_specs: bool,
        /// `--use-low-relevance` - keep web sources that would otherwise be
        /// filtered out as low-relevance. By default the web-gathering phase
        /// discards sources whose query-match ratio falls below the "Low"
        /// threshold; this flag disables that filter so every fetched page is
        /// retained regardless of relevance score.
        use_low_relevance: bool,
        /// `--papers` - include scholarly search engines (e.g. OpenAlex) during
        /// the web-gathering phase. Scholarly engines are excluded by default;
        /// this flag opts back in so their hits are captured.
        papers: bool,
        /// `--use-pdf` - does nothing, and is accepted for commands written when
        /// PDFs were read only with it.
        use_pdf: bool,
        /// `--oa-enable` / `--no-oa` - per-run open-access recovery override.
        /// `Some(true)` forces OA recovery on, `Some(false)` forces it off, and
        /// `None` defers to `research.open_access_recovery` in `codemason.json`
        /// (which itself defaults to off).
        oa_recovery: Option<bool>,
        /// `--fetch-timeout-secs N` - override the per-page fetch timeout.
        /// Pages that take longer than this are treated as a fetch failure so
        /// one slow URL cannot stall the whole gather pass. The default is
        /// 30 seconds.
        fetch_timeout_secs: Option<u64>,
        /// `--web-phase-timeout-secs N` / `--web-time N` - optional
        /// wall-clock timeout for the entire web-gathering phase (Milestone
        /// H-001). When the deadline passes, everything gathered so far is
        /// ingested and the run proceeds to analysis/synthesis. `0` disables
        /// the timeout.
        web_phase_timeout_secs: Option<u64>,
        /// `--local-phase-timeout-secs N` - optional wall-clock timeout for the
        /// entire local-gathering phase (Milestone H-001). When set, the phase
        /// is aborted if it exceeds `N` seconds and a diagnostic is emitted so
        /// a slow filesystem scan cannot stall the session. When `None`, no
        /// phase-level timeout is applied.
        local_phase_timeout_secs: Option<u64>,
        /// `--search-max-retries N` - maximum retry attempts for a failed
        /// sub-query search (Milestone H-002). Defaults to 2. `0` disables
        /// retries.
        search_max_retries: Option<u32>,
        /// `--search-retry-base-delay-ms N` - base delay in milliseconds for
        /// the first search-retry backoff (Milestone H-002). Subsequent
        /// retries double this value. Defaults to 200 ms.
        search_retry_base_delay_ms: Option<u64>,
        /// `--max-web-results N` - override the maximum number of web sources
        /// to capture.
        max_web_results: Option<usize>,
        /// `--max-search-calls N` - hard cap on the total number of web-search
        /// calls the run may issue, shared across all supervisor/competitive
        /// researchers and gather passes. When `None`, no cap is applied.
        max_search_calls: Option<usize>,
        /// `--max-queries N` - cap on the number of search queries produced by
        /// the topic-decomposition step. When `None` the configured
        /// `research.max_queries` value (default 20) is used; `0` means
        /// "unbounded" (FR-006, FR-014, FR-016).
        max_queries: Option<usize>,
        /// `--max-local-sources N` - override the maximum number of in-project
        /// local sources to capture.
        max_local_sources: Option<usize>,
        /// `--max-synthesis-sources N` - override the maximum number of sources
        /// sent to the LLM synthesis engine.
        max_synthesis_sources: Option<usize>,
        /// `--max-concepts N` - maximum number of concepts rendered in the
        /// report's `## Concepts` block. When `None` the configured
        /// `research.max_concepts` value (default 5) is used; `0` means
        /// "unbounded" (FR-006, FR-014, FR-016).
        max_concepts: Option<usize>,
        /// `--max-findings N` - maximum number of findings rendered in the
        /// report's `## Findings` block. When `None` the configured
        /// `research.max_findings` value (default 20) is used; `0` means
        /// "unbounded" (FR-007, FR-014, FR-016).
        max_findings: Option<usize>,
        /// `--brief <text>` - explicit research brief (FR-004 brief context).
        brief: Option<String>,
        /// `--evaluate` - run the deterministic self-evaluation scorecard and
        /// append it to the assembled report (FR-008 / T-015).
        evaluate: bool,
        /// `--review-plan` - show the search plan for approval before any web
        /// search (gap G5).
        review_plan: bool,
        /// `--collection <name>` - create the item in this collection (gap G6).
        collection: Option<String>,
        /// `--tag <tag>` (repeatable, or comma-separated) - item labels.
        tags: Vec<String>,
        /// `--url-cloak` - defang web URLs emitted in the `Sources` bullets
        /// and the `References Index` table of `RESEARCH.md` (and the
        /// `Sources Reference` table of `CORPA.md`) so they are written as
        /// plain text rather than clickable links. Used when the report is
        /// consumed by tooling that rejects or flags live URLs.
        url_cloak: bool,
        /// `--ignore-site-rules` - read pages without fetching or applying the
        /// `robots.txt` and `agents.txt` of their sites. Off by default.
        ignore_site_rules: bool,
        /// `--age <span>` - reject web sources published longer ago than this
        /// span (`30d`, `6m`, `2y`). When set, a web source with no
        /// publication date is rejected too. When absent, publication age is
        /// not filtered.
        max_age: Option<crate::source_age::AgeSpan>,
        /// `--site <list>` / `--exclude-site <list>` / `--prefer-sites` - the
        /// site filter for web search hits. Empty when no site flag is given.
        domain_filter: crate::domain_filter::DomainFilter,
        /// `--type report|compare|track`; `None` means report.
        research_type: Option<String>,
        /// `--alternative <name>` (repeatable): options to compare.
        alternatives: Vec<String>,
        /// `--property <text>` (repeatable): what to compare or watch.
        properties: Vec<String>,
        /// `--no-review` - do not pause to review the plan.
        no_review: bool,
    },
    /// `codemason research open <name>`
    Open {
        /// URL-safe research item name.
        name: String,
    },
    /// `codemason research list [--all] [--json]`
    List {
        /// `--all` - include archived items.
        all: bool,
        /// `--json` - emit JSON instead of a human-readable table.
        json: bool,
    },
    /// `codemason research show <name> [--json]`
    Show {
        /// URL-safe research item name.
        name: String,
        /// `--json` - emit JSON instead of a human-readable summary.
        json: bool,
    },
    /// `codemason research search <query> [--json]`
    Search {
        /// Free-form search query.
        query: String,
        /// `--json` - emit JSON instead of a human-readable table.
        json: bool,
    },
    /// `codemason research delete <name> [--yes]`
    Delete {
        /// URL-safe research item name.
        name: String,
        /// `--yes` - skip the confirmation prompt.
        yes: bool,
    },
    /// `codemason research archive <name>`
    Archive {
        /// URL-safe research item name.
        name: String,
    },
    /// `codemason research unarchive <name>` - return an archived item to
    /// `complete`, so lists show it again (R-32).
    Unarchive {
        /// URL-safe research item name.
        name: String,
    },
    /// `codemason research continue <name> [--message <text>]`
    Continue {
        /// URL-safe research item name.
        name: String,
        /// Optional follow-up message for the resumed session.
        message: Option<String>,
    },
    /// `codemason research update <name> [--type track [--property <text>]
    /// [--no-review]]` - replay the invocation recorded in the item's
    /// frontmatter and overwrite `RESEARCH.md`.
    Update {
        /// URL-safe research item name.
        name: String,
        /// `--type track`: turn a finished report into a tracker.
        track: Option<TrackFrom>,
    },
    /// `codemason research export <name> [--format pdf|docx|html|bib|ris]
    /// [--update]` - write the newest report, or a tracker's newest newsletter,
    /// to `research/<name>/export/` in that format.
    Export {
        /// URL-safe research item name.
        name: String,
        /// The export format; `pdf` when `--format` is omitted.
        format: crate::export::ExportFormat,
        /// Export the newest newsletter instead of the report.
        update: bool,
    },
    /// `/research schedule <name> <daily|weekly|monthly|schedule>
    /// [--notify-always]` - re-run the item on a schedule and alert when its
    /// findings change.
    Schedule {
        /// URL-safe research item name.
        name: String,
        /// A cadence word or a cron schedule expression (`every 2d`).
        schedule: String,
        /// Alert after every run, not only when findings change.
        notify_always: bool,
    },
    /// `/research ask <name> <question>` - answer a question from the item's
    /// own sources.
    Ask {
        /// URL-safe research item name.
        name: String,
        /// The question: every word after the name.
        question: String,
    },
    /// `/research plan approve|cancel <name>` - answer a run's plan review
    /// (gap G5).
    Plan {
        /// URL-safe research item name.
        name: String,
        /// `true` for `approve`, `false` for `cancel`.
        approve: bool,
    },
    /// `/research collection list|show|create|delete ...` - manage research
    /// collections (gap G6).
    Collection(CollectionAction),
    /// `/research extract <name> --column "Name: instruction" ... | --rerun`
    /// - build an extraction table from the item's sources (gap G7).
    Extract {
        /// URL-safe research item name.
        name: String,
        /// Each `--column` as typed; empty with `--rerun`.
        columns: Vec<String>,
        /// Re-use the item's saved columns.
        rerun: bool,
    },
    /// `/research move <name> <collection|none>` - put an item in a
    /// collection, or take it out with `none` (gap G6).
    Move {
        /// URL-safe research item name.
        name: String,
        /// The collection, or `None` to take the item out of its collection.
        collection: Option<String>,
    },
    /// `/research unschedule <name>` - remove the item's schedule.
    Unschedule {
        /// URL-safe research item name.
        name: String,
    },
    /// `codemason research cluster <name> [--force]`
    Cluster {
        /// URL-safe research item name.
        name: String,
        /// `--force` - regenerate cluster files even if they already exist.
        force: bool,
    },
    /// `codemason research deck <name> [flags]` - write a diff deck for the item
    /// from two of its dated reports (spec `diffdeck`, FR-001).
    Deck {
        /// URL-safe research item name.
        name: String,
        /// `--from <YYYY-MM-DD>` - the older (baseline) report's date stamp
        /// (FR-007). Alone, it pairs with the next newer dated report.
        from: Option<String>,
        /// `--to <YYYY-MM-DD>` - the newer (current) report's date stamp
        /// (FR-007). Alone, it pairs with the next older dated report.
        to: Option<String>,
        /// `--elements <list>` - comma-separated element names to restrict the
        /// deck to, already resolved to the six `diffdeck` elements in the
        /// FR-003 precedence order (FR-014). Empty means every element.
        elements: Vec<crate::deck::DeckElement>,
        /// `--include-old` - also emit a slide for an element whose items are
        /// all unchanged (FR-015).
        include_old: bool,
        /// `--out <path>` - write the deck to this path instead of the default
        /// `DECK-<YYYY-MM-DD>.md` in the item directory (FR-016).
        out: Option<String>,
        /// `--force` - overwrite an existing deck file (FR-017).
        force: bool,
    },
    /// `codemason research config` - show effective research defaults.
    Config,
    /// `/research cancel <name>` - stop a run in progress (R-20).
    Cancel {
        /// URL-safe research item name.
        name: String,
    },
    /// `codemason research reindex` - rebuild `INDEX.md` and `.index.json`
    /// from every item on disk (after items were moved or removed by hand).
    Reindex,
    /// `codemason research help`
    Help,
    /// `create` was given an invalid argument value (for example a
    /// non-numeric `--max-concepts`). The payload is a human-readable
    /// description of the offending argument (FR-019).
    Invalid(String),
    /// Unknown/unsupported sub-command.
    Unknown(String),
}

impl ResearchCliCommand {
    /// Parse a full `codemason research ...` command string.
    ///
    /// Splits on whitespace, respecting double-quoted arguments, then
    /// dispatches to the verb-specific parser.
    ///
    /// Typed input is parsed strictly: an unknown `--flag` or a value flag with
    /// no value is reported as [`ResearchCliCommand::Invalid`] instead of being
    /// folded into the item name or topic.
    #[must_use]
    pub fn parse(input: &str) -> Self {
        Self::parse_with(input, true, false)
    }

    /// Parse a line as [`recorded_slash_invocation`] writes it, for running it
    /// again: as strict as [`ResearchCliCommand::parse`], but `\"` and `\\`
    /// stand for a quote and a backslash.
    #[must_use]
    pub fn parse_escaped(input: &str) -> Self {
        Self::parse_with(input, true, true)
    }

    /// Parse a recorded invocation for replay (`research update`).
    ///
    /// Unlike [`ResearchCliCommand::parse`], unknown `create` flags are
    /// tolerated: a CLI-recorded argv can carry flags of the program such as
    /// `--json` or `--log-level`, which must not stop an old run from replaying.
    /// Those of [`PROGRAM_SWITCHES`] and [`PROGRAM_VALUE_FLAGS`] are left out;
    /// any other one is topic text.
    #[must_use]
    pub(crate) fn parse_recorded(input: &str) -> Self {
        Self::parse_with(input, false, true)
    }

    fn parse_with(input: &str, strict: bool, escapes: bool) -> Self {
        // Typed input only: a CLI recording is `argv.join(" ")`, so a topic
        // that contained a literal `"` legitimately records an odd count and
        // must still replay.
        if strict && !quotes_are_closed(input, escapes) {
            return Self::Invalid("unterminated `\"` in arguments".to_string());
        }
        let (tokens, quoted) = if strict {
            split_tokens(input, escapes)
        } else {
            expand_equals_flags(split_recorded(input))
        };
        // A recorded line quotes a value that would otherwise read as a flag, so
        // a quoted token is a literal: a topic of `--use-local` is a topic, not
        // the switch. Typed input keeps its own reading, where quoting groups
        // words but a flag is still a flag.
        let literal: Vec<bool> = quoted.iter().map(|quoted| escapes && *quoted).collect();
        let args: Vec<&str> = tokens.iter().map(String::as_str).collect();
        if args.is_empty() {
            // A bare `/research` asks what the command can do.
            return Self::Help;
        }
        let command = match args[0] {
            "create" => Self::parse_create(&args[1..], &literal[1..], strict),
            "list" => Self::parse_list(&args[1..]),
            "show" => Self::parse_show(&args[1..]),
            "search" => Self::parse_search(&args[1..]),
            "open" => Self::parse_open(&args[1..]),
            "delete" => Self::parse_delete(&args[1..]),
            "archive" => Self::parse_archive(&args[1..]),
            "unarchive" => Self::Unarchive {
                name: Self::first_positional(&args[1..], &[]).unwrap_or_default(),
            },
            // `resume` is `continue` under its other name (R-21).
            "resume" => Self::parse_continue(&args[1..]),
            "continue" => Self::parse_continue(&args[1..]),
            "update" => Self::parse_update(&args[1..], &literal[1..]),
            "cluster" => Self::parse_cluster(&args[1..]),
            "export" => Self::parse_export(&args[1..]),
            "schedule" => Self::parse_schedule(&args[1..]),
            "ask" => {
                let mut words = args[1..].iter();
                Self::Ask {
                    name: words.next().map(|w| (*w).to_string()).unwrap_or_default(),
                    question: words.copied().collect::<Vec<_>>().join(" "),
                }
            }
            "unschedule" => Self::Unschedule {
                name: Self::first_positional(&args[1..], &[]).unwrap_or_default(),
            },
            "collection" => Self::parse_collection(&args[1..]),
            "extract" => Self::parse_extract(&args[1..]),
            "move" => match (args.get(1), args.get(2)) {
                (Some(name), Some(target)) => Self::Move {
                    name: (*name).to_string(),
                    collection: (*target != "none").then(|| (*target).to_string()),
                },
                _ => Self::Invalid(
                    "`move` requires a research item name and a collection (or `none`)".to_string(),
                ),
            },
            "plan" => match args.get(1).copied() {
                Some(choice @ ("approve" | "cancel")) => Self::Plan {
                    name: Self::first_positional(&args[2..], &[]).unwrap_or_default(),
                    approve: choice == "approve",
                },
                _ => Self::Invalid("`plan` requires `approve` or `cancel`".to_string()),
            },
            "deck" => Self::parse_deck(&args[1..]),
            "config" => Self::Config,
            "reindex" => Self::Reindex,
            "cancel" => Self::Cancel {
                name: Self::first_positional(&args[1..], &[]).unwrap_or_default(),
            },
            "help" | "--help" | "-h" => Self::Help,
            other => Self::Unknown(other.to_string()),
        };
        command.reject_missing_target()
    }

    /// The type of the run a `create` command names, with what it fixed in
    /// advance. Any other command gives the report defaults.
    ///
    /// # Errors
    ///
    /// The refusal of [`crate::recipe::recipe_options`].
    pub fn recipe_options(&self) -> Result<crate::recipe::RecipeOptions, String> {
        let Self::Create {
            research_type,
            alternatives,
            properties,
            no_review,
            mode,
            tier,
            format,
            iterations,
            chapter_count,
            template,
            brief,
            review_plan,
            clarify,
            max_queries,
            max_findings,
            from_urls,
            from_files,
            use_local,
            use_specs,
            sources_dir,
            max_local_sources,
            local_concurrency,
            local_phase_timeout_secs,
            ..
        } = self
        else {
            return Ok(crate::recipe::RecipeOptions::default());
        };
        // The flags that steer only the report pipeline (spec section 11).
        let report_flags = crate::recipe::given_report_flags([
            mode.is_some(),
            tier.is_some(),
            format.is_some(),
            iterations.is_some(),
            chapter_count.is_some(),
            template.is_some(),
            brief.is_some(),
            *review_plan,
            *clarify == Some(true),
            max_queries.is_some(),
            max_findings.is_some(),
            !from_urls.is_empty(),
            !from_files.is_empty(),
            *use_local,
            *use_specs,
            sources_dir.is_some(),
            max_local_sources.is_some(),
            local_concurrency.is_some(),
            local_phase_timeout_secs.is_some(),
        ]);
        crate::recipe::recipe_options(
            research_type.as_deref(),
            alternatives,
            properties,
            *no_review,
            &report_flags,
        )
        .map_err(|refusal| refusal.to_string())
    }

    /// Turn a verb parsed without its required name (or query/path) into a
    /// usage error naming what is missing, instead of passing an empty name
    /// on to the manager.
    fn reject_missing_target(self) -> Self {
        let missing = match &self {
            Self::Show { name, .. }
            | Self::Open { name }
            | Self::Delete { name, .. }
            | Self::Archive { name }
            | Self::Unarchive { name }
            | Self::Cancel { name }
            | Self::Continue { name, .. }
            | Self::Update { name, .. }
            | Self::Cluster { name, .. }
            | Self::Export { name, .. }
            | Self::Unschedule { name }
            | Self::Plan { name, .. }
            | Self::Extract { name, .. }
            | Self::Deck { name, .. } => name.is_empty().then_some("a research item name"),
            Self::Ask { name, question } => {
                if name.is_empty() {
                    Some("a research item name")
                } else {
                    question.trim().is_empty().then_some("a question")
                }
            }
            Self::Schedule { name, schedule, .. } => {
                if name.is_empty() {
                    Some("a research item name")
                } else {
                    schedule
                        .is_empty()
                        .then_some("a schedule (daily, weekly, monthly or `every <duration>`)")
                }
            }
            Self::Search { query, .. } => query.is_empty().then_some("a search query"),
            _ => None,
        };
        match missing {
            Some(what) => Self::Invalid(format!("`{}` requires {what}", self.verb())),
            None => self,
        }
    }

    /// The sub-command verb for a parsed command, for usage messages.
    const fn verb(&self) -> &'static str {
        match self {
            Self::Create { .. } => "create",
            Self::Open { .. } => "open",
            Self::List { .. } => "list",
            Self::Show { .. } => "show",
            Self::Search { .. } => "search",
            Self::Delete { .. } => "delete",
            Self::Archive { .. } => "archive",
            Self::Unarchive { .. } => "unarchive",
            Self::Continue { .. } => "continue",
            Self::Update { .. } => "update",
            Self::Cluster { .. } => "cluster",
            Self::Export { .. } => "export",
            Self::Schedule { .. } => "schedule",
            Self::Ask { .. } => "ask",
            Self::Unschedule { .. } => "unschedule",
            Self::Plan { .. } => "plan",
            Self::Collection(_) => "collection",
            Self::Extract { .. } => "extract",
            Self::Move { .. } => "move",
            Self::Deck { .. } => "deck",
            Self::Config => "config",
            Self::Reindex => "reindex",
            Self::Cancel { .. } => "cancel",
            Self::Help => "help",
            Self::Invalid(_) | Self::Unknown(_) => "research",
        }
    }

    /// Parse `extract <name> (--column <spec>)... | --rerun` (gap G7).
    fn parse_extract(rest: &[&str]) -> Self {
        let mut name = String::new();
        let mut columns = Vec::new();
        let mut rerun = false;
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match *word {
                "--column" => match words.next() {
                    Some(spec) => columns.push((*spec).to_string()),
                    None => return Self::Invalid("`--column` requires a value".to_string()),
                },
                "--rerun" => rerun = true,
                other if other.starts_with("--") => {
                    return Self::Invalid(format!("unknown extract flag `{other}`"));
                }
                other if name.is_empty() => name = other.to_string(),
                other => {
                    return Self::Invalid(format!("unexpected extract argument `{other}`"));
                }
            }
        }
        if name.is_empty() {
            return Self::Invalid("`extract` requires a research item name".to_string());
        }
        if columns.is_empty() && !rerun {
            return Self::Invalid(
                "`extract` requires --column \"Name: instruction\" or --rerun".to_string(),
            );
        }
        Self::Extract {
            name,
            columns,
            rerun,
        }
    }

    /// Parse `collection <action> ...` (gap G6).
    fn parse_collection(rest: &[&str]) -> Self {
        let name = rest.get(1).map(|n| (*n).to_string());
        let action = match (rest.first().copied(), name) {
            (Some("list") | None, _) => CollectionAction::List,
            (Some("show"), Some(name)) => CollectionAction::Show { name },
            (Some("delete"), Some(name)) => CollectionAction::Delete { name },
            (Some("create"), Some(name)) => CollectionAction::Create {
                name,
                instructions: rest.get(2..).unwrap_or_default().join(" "),
            },
            (Some(verb @ ("show" | "delete" | "create")), None) => {
                return Self::Invalid(format!("`collection {verb}` requires a collection name"));
            }
            (Some(other), _) => {
                return Self::Invalid(format!(
                    "`collection {other}`: expected list, show, create or delete"
                ));
            }
        };
        Self::Collection(action)
    }

    /// Parse the words after `create`. A word marked in `literal` is a value,
    /// also when it looks like a flag.
    fn parse_create(rest: &[&str], literal: &[bool], strict: bool) -> Self {
        let is_literal = |at: usize| literal.get(at).copied().unwrap_or(false);
        let mut i = 0;
        let mut name: Option<String> = None;
        let mut topic_words: Vec<&str> = Vec::new();
        let mut from_urls: Vec<String> = Vec::new();
        let mut from_files: Vec<String> = Vec::new();
        let mut iterations: Option<u32> = None;
        let mut depth: Option<String> = None;
        let mut tier: Option<String> = None;
        let mut mode: Option<String> = None;
        let mut summarization_model: Option<String> = None;
        let mut research_model: Option<String> = None;
        let mut compression_model: Option<String> = None;
        let mut final_report_model: Option<String> = None;
        let mut max_concurrent_research_units: Option<usize> = None;
        let mut clarify: Option<bool> = None;
        let mut format: Option<String> = None;
        let mut sources_dir: Option<String> = None;
        let mut template: Option<String> = None;
        let mut fetch_concurrency: Option<usize> = None;
        let mut fetch_timeout_secs: Option<u64> = None;
        let mut local_concurrency: Option<usize> = None;
        let mut web_phase_timeout_secs: Option<u64> = None;
        let mut local_phase_timeout_secs: Option<u64> = None;
        let mut search_max_retries: Option<u32> = None;
        let mut search_retry_base_delay_ms: Option<u64> = None;
        let mut use_local = false;
        let mut use_specs = false;
        let mut use_low_relevance = false;
        let mut papers = false;
        let mut use_pdf = false;
        let mut oa_recovery: Option<bool> = None;
        let mut max_web_results: Option<usize> = None;
        let mut max_search_calls: Option<usize> = None;
        let mut max_queries: Option<usize> = None;
        let mut chapter_count: Option<usize> = None;
        let mut max_local_sources: Option<usize> = None;
        let mut max_synthesis_sources: Option<usize> = None;
        let mut max_concepts: Option<usize> = None;
        let mut max_findings: Option<usize> = None;
        let mut brief: Option<String> = None;
        let mut evaluate = false;
        let mut review_plan = false;
        let mut collection: Option<String> = None;
        let mut tags: Vec<String> = Vec::new();
        let mut url_cloak = false;
        let mut ignore_site_rules = false;
        let mut max_age: Option<crate::source_age::AgeSpan> = None;
        let mut sites: Vec<String> = Vec::new();
        let mut exclude_sites: Vec<String> = Vec::new();
        let mut prefer_sites = false;
        let mut research_type: Option<String> = None;
        let mut alternatives: Vec<String> = Vec::new();
        let mut properties: Vec<String> = Vec::new();
        let mut no_review = false;
        // Set when `--max-concepts` / `--max-findings` receives a value that is
        // not a non-negative integer, so the run is rejected instead of the
        // invalid argument being silently ignored (FR-019).
        let mut invalid: Option<String> = None;
        // Set (strict parsing only) for an unknown `--flag` or a value flag
        // with no value. The first such argument wins and is reported before
        // anything else, so a typo never becomes the item name or topic.
        let mut rejected: Option<String> = None;

        while i < rest.len() {
            let arg = rest[i];
            if is_literal(i) {
                if name.is_none() {
                    name = Some(arg.to_string());
                } else {
                    topic_words.push(arg);
                }
                i += 1;
                continue;
            }
            match arg {
                flag if CREATE_VALUE_FLAGS.contains(&flag) => {
                    // Typed input: a missing value, or another `--flag` where
                    // the value belongs, is refused without consuming that
                    // flag (`--depth --use-local` must not set depth to
                    // "--use-local" and drop `--use-local`).
                    let is_flag = |next: &&str| next.starts_with("--") && !is_literal(i + 1);
                    if strict && rest.get(i + 1).is_none_or(is_flag) {
                        if rejected.is_none() {
                            rejected = Some(format!("`{arg}` requires a value"));
                        }
                        i += 1;
                        continue;
                    }
                    i += 1;
                    if let Some(v) = rest.get(i) {
                        match arg {
                            "--from-url" | "--from-urls" => from_urls.push((*v).to_string()),
                            "--from-file" | "--from-files" => {
                                from_files.push((*v).to_string());
                            }
                            "--depth" => depth = Some((*v).to_string()),
                            "--type" => research_type = Some((*v).to_string()),
                            "--alternative" => alternatives.push((*v).to_string()),
                            "--property" => properties.push((*v).to_string()),
                            "--tier" => tier = Some((*v).to_string()),
                            "--mode" => mode = Some((*v).to_string()),
                            "--summarization-model" => {
                                summarization_model = Some((*v).to_string());
                            }
                            "--research-model" => research_model = Some((*v).to_string()),
                            "--compression-model" => compression_model = Some((*v).to_string()),
                            "--final-report-model" => {
                                final_report_model = Some((*v).to_string());
                            }
                            "--sources-dir" => sources_dir = Some((*v).to_string()),
                            "--template" => template = Some((*v).to_string()),
                            "--fetch-concurrency" | "--fetch-concurrently" => match v.parse() {
                                Ok(n) => fetch_concurrency = Some(n),
                                Err(_) => invalid = Some(format!("{arg} {v}: expected an integer")),
                            },
                            "--local-concurrently" => match v.parse() {
                                Ok(n) => local_concurrency = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--local-concurrently {v}: expected an integer"
                                    ))
                                }
                            },
                            "--fetch-timeout-secs" => match v.parse() {
                                Ok(n) => fetch_timeout_secs = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--fetch-timeout-secs {v}: expected an integer"
                                    ))
                                }
                            },
                            "--web-phase-timeout-secs" | "--web-time" => match v.parse() {
                                Ok(n) => web_phase_timeout_secs = Some(n),
                                Err(_) => {
                                    invalid = Some(format!("{arg} {v}: expected an integer"));
                                }
                            },
                            "--local-phase-timeout-secs" => match v.parse() {
                                Ok(n) => local_phase_timeout_secs = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--local-phase-timeout-secs {v}: expected an integer"
                                    ))
                                }
                            },
                            "--search-max-retries" => match v.parse() {
                                Ok(n) => search_max_retries = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--search-max-retries {v}: expected an integer"
                                    ))
                                }
                            },
                            "--search-retry-base-delay-ms" => match v.parse() {
                                Ok(n) => search_retry_base_delay_ms = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--search-retry-base-delay-ms {v}: expected an integer"
                                    ))
                                }
                            },
                            "--max-web-results" => match v.parse() {
                                Ok(n) => max_web_results = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--max-web-results {v}: expected an integer"))
                                }
                            },
                            "--max-search-calls" => match v.parse() {
                                Ok(n) => max_search_calls = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--max-search-calls {v}: expected an integer"))
                                }
                            },
                            "--max-queries" => match v.parse() {
                                Ok(n) => max_queries = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--max-queries {v}: expected an integer"))
                                }
                            },
                            "--chapter-count" => match v.parse() {
                                Ok(n) => chapter_count = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--chapter-count {v}: expected an integer"))
                                }
                            },
                            "--max-local-sources" => match v.parse() {
                                Ok(n) => max_local_sources = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--max-local-sources {v}: expected an integer"
                                    ))
                                }
                            },
                            "--max-synthesis-sources" => match v.parse() {
                                Ok(n) => max_synthesis_sources = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--max-synthesis-sources {v}: expected an integer"
                                    ))
                                }
                            },
                            "--iterations" => match v.parse() {
                                Ok(n) => iterations = Some(n),
                                Err(_) => {
                                    invalid = Some(format!("--iterations {v}: expected an integer"))
                                }
                            },
                            "--max-concurrent-research-units" => match v.parse() {
                                Ok(n) => max_concurrent_research_units = Some(n),
                                Err(_) => {
                                    invalid = Some(format!(
                                        "--max-concurrent-research-units {v}: expected an integer"
                                    ))
                                }
                            },
                            "--format" => format = Some((*v).to_string()),
                            "--max-concepts" => match v.parse() {
                                Ok(n) => max_concepts = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--max-concepts {v}: expected an integer"))
                                }
                            },
                            "--max-findings" => match v.parse() {
                                Ok(n) => max_findings = Some(n),
                                Err(_) => {
                                    invalid =
                                        Some(format!("--max-findings {v}: expected an integer"))
                                }
                            },
                            "--brief" => brief = Some((*v).to_string()),
                            "--collection" => collection = Some((*v).to_string()),
                            "--tag" => tags.extend(
                                v.split(',')
                                    .map(str::trim)
                                    .filter(|t| !t.is_empty())
                                    .map(str::to_string),
                            ),
                            "--site" => {
                                sites.extend(crate::domain_filter::split_site_list(v));
                            }
                            "--exclude-site" => {
                                exclude_sites.extend(crate::domain_filter::split_site_list(v));
                            }
                            "--age" | "--max-age" => match crate::source_age::AgeSpan::parse(v) {
                                Ok(span) => max_age = Some(span),
                                Err(e) => invalid = Some(format!("{arg} {v}: {e}")),
                            },
                            _ => {
                                // Unreachable: the outer guard covers every flag
                                // reaching here. Treated as a consumed value
                                // rather than panicking if the two lists diverge.
                            }
                        }
                    }
                }
                "--use-local" => use_local = true,
                "--use-specs" => use_specs = true,
                "--use-low-relevance" => use_low_relevance = true,
                "--papers" => papers = true,
                "--use-pdf" => use_pdf = true,
                "--oa-enable" => oa_recovery = Some(true),
                "--no-oa" => oa_recovery = Some(false),
                "--clarify" => clarify = Some(true),
                "--no-clarify" => clarify = Some(false),
                "--evaluate" => evaluate = true,
                "--review-plan" => review_plan = true,
                "--url-cloak" => url_cloak = true,
                "--ignore-site-rules" => ignore_site_rules = true,
                "--prefer-sites" => prefer_sites = true,
                "--no-review" => no_review = true,
                switch if !strict && PROGRAM_SWITCHES.contains(&switch) => {}
                // Its value is skipped too.
                flag if !strict && PROGRAM_VALUE_FLAGS.contains(&flag) => i += 1,
                _ if strict && arg.starts_with("--") => {
                    if rejected.is_none() {
                        rejected = Some(format!("unknown flag `{arg}` for `create`"));
                    }
                }
                _ => {
                    if name.is_none() {
                        name = Some(arg.to_string());
                    } else {
                        topic_words.push(arg);
                    }
                }
            }
            i += 1;
        }
        if let Some(message) = rejected {
            return Self::Invalid(message);
        }
        let Some(name) = name else {
            return Self::Invalid(CREATE_MISSING_NAME.to_string());
        };
        // `invalid` carries `<flag> <value>: <reason>`; quote the flag and its
        // value so the message renders as balanced inline code.
        if let Some(arg) = invalid {
            return Self::Invalid(match arg.split_once(": ") {
                Some((flag_value, reason)) => {
                    format!("invalid value for `{flag_value}`: {reason}")
                }
                None => format!("invalid value for `{arg}`"),
            });
        }
        let topic = topic_words.join(" ");
        let command = Self::Create {
            name,
            topic,
            from_urls,
            from_files,
            iterations,
            depth,
            tier,
            mode,
            summarization_model,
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
            oa_recovery,
            fetch_timeout_secs,
            local_concurrency,
            web_phase_timeout_secs,
            local_phase_timeout_secs,
            search_max_retries,
            search_retry_base_delay_ms,
            max_web_results,
            max_search_calls,
            max_queries,
            chapter_count,
            max_local_sources,
            max_synthesis_sources,
            max_concepts,
            max_findings,
            brief,
            evaluate,
            review_plan,
            collection,
            tags,
            url_cloak,
            ignore_site_rules,
            max_age,
            domain_filter: crate::domain_filter::DomainFilter::new(
                sites,
                exclude_sites,
                prefer_sites,
            ),
            research_type,
            alternatives,
            properties,
            no_review,
        };
        match command.recipe_options() {
            Ok(_) => command,
            Err(message) => Self::Invalid(message),
        }
    }

    fn is_flag(arg: &str) -> bool {
        arg.starts_with('-')
    }

    /// Return the value of the first positional argument, skipping consumed
    /// flag-value pairs.
    ///
    /// `value_flags` lists flags whose *next* token is a value (not a
    /// positional). Without this, a flag value like `--message hello` would
    /// swallow `"hello"` as the item name. Pass an empty slice when no value
    /// flags are expected.
    fn first_positional(rest: &[&str], value_flags: &[&str]) -> Option<String> {
        let mut i = 0;
        while i < rest.len() {
            let arg = rest[i];
            if value_flags.contains(&arg) {
                // Skip both the flag and its value.
                i += 2;
                continue;
            }
            if !Self::is_flag(arg) {
                return Some(arg.to_string());
            }
            i += 1;
        }
        None
    }

    /// Refuse the first flag (`-x` or `--x`, as [`Self::is_flag`] reads them)
    /// that `verb` does not take (R-49), so a typo such as `list --archived`
    /// is reported instead of silently ignored.
    fn unknown_flag(verb: &str, rest: &[&str], allowed: &[&str]) -> Option<Self> {
        // `-h`/`--help` after the verb asks for help, as it does before it.
        if rest.iter().any(|arg| matches!(*arg, "-h" | "--help")) {
            return Some(Self::Help);
        }
        rest.iter()
            .find(|arg| Self::is_flag(arg) && !allowed.contains(arg))
            .map(|arg| Self::Invalid(format!("unknown flag `{arg}` for `{verb}`")))
    }

    fn parse_list(rest: &[&str]) -> Self {
        if let Some(refused) = Self::unknown_flag("list", rest, &["--all", "--json"]) {
            return refused;
        }
        Self::List {
            all: rest.contains(&"--all"),
            json: rest.contains(&"--json"),
        }
    }

    fn parse_show(rest: &[&str]) -> Self {
        if let Some(refused) = Self::unknown_flag("show", rest, &["--json"]) {
            return refused;
        }
        Self::Show {
            name: Self::first_positional(rest, &[]).unwrap_or_default(),
            json: rest.contains(&"--json"),
        }
    }

    fn parse_search(rest: &[&str]) -> Self {
        // Only the `--json` switch is a flag here; any other word (including
        // one starting with `-`) is part of the query.
        let query = rest
            .iter()
            .filter(|a| **a != "--json")
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        Self::Search {
            query,
            json: rest.contains(&"--json"),
        }
    }

    fn parse_open(rest: &[&str]) -> Self {
        Self::Open {
            name: Self::first_positional(rest, &[]).unwrap_or_default(),
        }
    }

    fn parse_delete(rest: &[&str]) -> Self {
        if let Some(refused) = Self::unknown_flag("delete", rest, &["--yes"]) {
            return refused;
        }
        Self::Delete {
            name: Self::first_positional(rest, &[]).unwrap_or_default(),
            yes: rest.contains(&"--yes"),
        }
    }

    fn parse_archive(rest: &[&str]) -> Self {
        Self::Archive {
            name: Self::first_positional(rest, &[]).unwrap_or_default(),
        }
    }

    /// Parse `continue <name> [message...]` or `continue <name> --message <text>`.
    ///
    /// Words after the name are the follow-up message, matching
    /// `codemason research continue <name> <message...>`; an explicit
    /// `--message` wins over them.
    fn parse_continue(rest: &[&str]) -> Self {
        let mut name: Option<String> = None;
        let mut flagged: Option<String> = None;
        let mut words: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            let arg = rest[i];
            if arg == "--message" {
                i += 1;
                if let Some(v) = rest.get(i) {
                    flagged = Some((*v).to_string());
                }
            } else if name.is_none() {
                if !Self::is_flag(arg) {
                    name = Some(arg.to_string());
                }
            } else {
                words.push(arg);
            }
            i += 1;
        }
        let message = flagged.or_else(|| (!words.is_empty()).then(|| words.join(" ")));
        Self::Continue {
            name: name.unwrap_or_default(),
            message,
        }
    }

    /// Parse `update <name> [--type track [--property <text>] [--no-review]]`.
    /// Other arguments are tolerated and ignored so the recorded CLI/TUI/HTTP
    /// invocation forms replay unchanged. A word marked in `literal` is a value,
    /// also when it looks like a flag.
    fn parse_update(rest: &[&str], literal: &[bool]) -> Self {
        let mut research_type: Option<&str> = None;
        let mut from = TrackFrom::default();
        let mut words = rest.iter().copied().zip(literal.iter().copied());
        while let Some((word, _)) = words.next() {
            let (flag, inline) = match word.split_once('=') {
                Some((flag, value)) if UPDATE_VALUE_FLAGS.contains(&flag) => (flag, Some(value)),
                _ => (word, None),
            };
            if flag == "--no-review" {
                from.no_review = true;
            }
            if !UPDATE_VALUE_FLAGS.contains(&flag) {
                continue;
            }
            let value = inline.or_else(|| {
                let next = words.next();
                next.filter(|(value, literal)| *literal || !value.starts_with("--"))
                    .map(|(value, _)| value)
            });
            let Some(value) = value else {
                return Self::Invalid(format!("`{flag}` requires a value"));
            };
            if flag == "--type" {
                research_type = Some(value);
            } else {
                from.properties.push(value.to_string());
            }
        }
        match track_from(research_type, from) {
            Ok(track) => Self::Update {
                name: Self::first_positional(rest, UPDATE_VALUE_FLAGS).unwrap_or_default(),
                track,
            },
            Err(message) => Self::Invalid(message),
        }
    }

    /// Parse `export <name> [--format <fmt>] [--update]`; an unknown format is refused
    /// naming the accepted ones.
    fn parse_export(rest: &[&str]) -> Self {
        let known = |a: &str| matches!(a, "--format" | "--update") || a.starts_with("--format=");
        if let Some(flag) = rest.iter().find(|a| a.starts_with("--") && !known(a)) {
            return Self::Invalid(format!("unknown flag `{flag}` for `export`"));
        }
        let name = Self::first_positional(rest, &["--format"]).unwrap_or_default();
        let raw = rest
            .iter()
            .position(|a| *a == "--format")
            .and_then(|i| rest.get(i + 1))
            .copied()
            .or_else(|| rest.iter().find_map(|a| a.strip_prefix("--format=")));
        let format = match raw {
            None => crate::export::ExportFormat::Pdf,
            Some(raw) => match crate::export::ExportFormat::parse(raw) {
                Some(format) => format,
                None => {
                    return Self::Invalid(format!(
                        "invalid value for `--format {raw}`: expected pdf, docx, html, bib or ris"
                    ));
                }
            },
        };
        let update = rest.contains(&"--update");
        Self::Export {
            name,
            format,
            update,
        }
    }

    /// Parse `schedule <name> <schedule words...> [--notify-always]`: every
    /// word after the name that is not the flag is the schedule.
    fn parse_schedule(rest: &[&str]) -> Self {
        if let Some(flag) = rest
            .iter()
            .find(|a| a.starts_with("--") && **a != "--notify-always")
        {
            return Self::Invalid(format!("unknown flag `{flag}` for `schedule`"));
        }
        let mut words = rest.iter().filter(|a| !a.starts_with("--"));
        let name = words.next().map(|w| (*w).to_string()).unwrap_or_default();
        let schedule = words.copied().collect::<Vec<_>>().join(" ");
        Self::Schedule {
            name,
            schedule,
            notify_always: rest.contains(&"--notify-always"),
        }
    }

    fn parse_cluster(rest: &[&str]) -> Self {
        Self::Cluster {
            name: Self::first_positional(rest, &[]).unwrap_or_default(),
            force: rest.contains(&"--force"),
        }
    }

    /// Parse `deck <name> [--from <date>] [--to <date>] [--elements <list>]
    /// [--include-old] [--out <path>] [--force]` (spec `diffdeck` T-009).
    ///
    /// Every value is validated at parse time so an unusable invocation is
    /// reported against the flag that produced it rather than surfacing later
    /// from the orchestration:
    ///
    /// - `--from` / `--to` must be a real `YYYY-MM-DD` date, refused as
    ///   [`ResearchCliCommand::Invalid`] naming the flag, the value, and the
    ///   accepted form (FR-020's date half; whether a report exists for that
    ///   date is only knowable from disk, so the run reports it);
    /// - `--elements` must be a non-empty comma-separated list whose every
    ///   entry names one of the six [`DeckElement`]s (matched
    ///   case-insensitively, accepting the label or the report heading), and
    ///   the resolved elements are deduplicated and returned in FR-003
    ///   precedence order (FR-014);
    /// - a flag that requires a value and is given none is refused rather than
    ///   silently dropped.
    ///
    /// The first offending argument wins, so the caller reports one actionable
    /// message at a time. `--force` and `--include-old` are plain switches.
    fn parse_deck(rest: &[&str]) -> Self {
        let mut from: Option<String> = None;
        let mut to: Option<String> = None;
        let mut elements: Vec<DeckElement> = Vec::new();
        let mut include_old = false;
        let mut out: Option<String> = None;
        let mut force = false;
        let mut invalid: Option<String> = None;
        let mut i = 0;
        while i < rest.len() {
            let arg = rest[i];
            match arg {
                "--from" | "--to" | "--elements" | "--out" => {
                    i += 1;
                    let Some(value) = rest.get(i) else {
                        invalid = Some(format!("{arg} requires a value"));
                        break;
                    };
                    match arg {
                        "--from" | "--to" => match validate_deck_stamp(arg, value) {
                            Ok(stamp) => {
                                if arg == "--from" {
                                    from = Some(stamp);
                                } else {
                                    to = Some(stamp);
                                }
                            }
                            Err(message) => {
                                invalid = Some(message);
                                break;
                            }
                        },
                        "--elements" => match parse_deck_elements(value) {
                            Ok(parsed) => elements = parsed,
                            Err(message) => {
                                invalid = Some(message);
                                break;
                            }
                        },
                        _ => out = Some((*value).to_string()),
                    }
                }
                "--include-old" => include_old = true,
                "--force" => force = true,
                _ => {}
            }
            i += 1;
        }
        if let Some(message) = invalid {
            return Self::Invalid(message);
        }
        Self::Deck {
            name: Self::first_positional(rest, DECK_VALUE_FLAGS)
                .unwrap_or_default()
                .to_string(),
            from,
            to,
            elements,
            include_old,
            out,
            force,
        }
    }

    /// Build the help message shown for `/research help`.
    ///
    /// The `--elements` help names the accepted element values from
    /// [`deck_element_names`], which is derived from
    /// [`crate::deck::DeckElement::label`] - the same list the refusal message
    /// and the CLI's usage error print. Interpolating it rather than repeating
    /// the names here is what keeps the help from advertising a value the
    /// parser would reject.
    #[must_use]
    pub fn build_help_message() -> String {
        Self::build_help_message_for("cdmn research")
    }

    /// Build the help message with `prefix` as the command spelling, so the
    /// TUI shows `/research` and the CLI shows `cdmn research`.
    #[must_use]
    pub fn build_help_message_for(prefix: &str) -> String {
        format!(
            r"Available `{prefix}` commands:

Types (`create <name> <topic> --type <type>`):
  report    What is known about this topic? (default)
  compare   Which of these options should I choose?
  track     What is new or different since last time?

Commands:
  create <name> [topic] [flags]    Start a new research run
  list [--all] [--json]            List research items
  show <name> [--json]             Show one research item
  open <name>                      Open a research item in the viewer
  search <query> [--json]          Search research items
  delete <name> [--yes]            Delete a research item
  archive <name>                   Archive a research item
  unarchive <name>                 Return an archived item to the list
  continue <name> [--message ...]  Continue a run (resume: same), with a follow-up
  update <name> [--type track [--property <text>] [--no-review]]
                                   Replay the recorded invocation for a run; with
                                   --type track turn a finished report into a tracker
  cancel <name>                    Stop a run in progress
  cluster <name> [--force]         Extract concept clusters for a run
  export <name> [--format <fmt>] [--update]
                                   Export the newest report (pdf, docx, html, bib, ris),
                                   or with --update a tracker's newest newsletter
  schedule <name> <when> [--notify-always]
                                   Re-run on a schedule (daily, weekly, monthly or
                                   `every <duration>`); alert when findings change
  unschedule <name>                Remove a run's schedule
  ask <name> <question>            Answer a question from a run's own sources
  plan approve|cancel <name>       Answer a --review-plan run's plan
  collection list|show|create|delete [name] [instructions]
                                   Manage research collections
  move <name> <collection|none>    Put an item in a collection
  extract <name> --column <col> [--column ...] | --rerun
                                   Build a table from a run's sources, one row per
                                   source; <col> is `Name: instruction`, quoted
  deck <name> [flags]              Write a diff deck from two dated reports
  config                           Show the effective `research` settings
  reindex                          Rebuild the research index from disk
  help                             Show this help message

Common create flags:
  --type report|compare|track                        Kind of research (default report)
  --depth shallow|standard|deep
  --age <SPAN>                                       Reject web sources older than SPAN (30d, 6m, 2y);
                                                     implies rejecting undated web sources; the window
                                                     start date is appended to every search query
  --alternative <NAME> (repeatable)                  An option to compare (compare)
  --property <TEXT> (repeatable)                     What to compare or watch (compare, track)
  --no-review                                        Do not pause to review the plan
                                                     (compare, track)

Expert options:
  --from-url <URL> (repeatable)                      Seed the run from URL(s)
  --from-file <PATH> (repeatable)                    Seed the run from file(s)
  --iterations N                                     Gather-loop iteration budget
  --tier light|full|dissertation
  --chapter-count N                                  Dissertation chapters (default 5, max 12)
  --mode tiered|supervisor|competitive (competitive implies --format comparison-table)
                                                     (see --type compare)
  --format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter
  --sources-dir <dir>                                Extra local sources directory
  --template <name>                                  Output template override
  --summarization-model <provider:model>             Per-page webpage summariser
  --research-model <provider:model>                  Sub-topic researcher model
  --compression-model <provider:model>               Intermediate-compression model
  --final-report-model <provider:model>              Final-report writer model
  --max-concurrent-research-units N                  Parallel researcher cap (default 5)
  --fetch-concurrency N                              Parallel page fetch cap (default 10)
  --local-concurrently N                             Parallel local reads (default 8)
  --fetch-timeout-secs N                             Per-fetch timeout (default 30)
  --web-phase-timeout-secs | --web-time N            Web phase wall-clock budget
  --local-phase-timeout-secs N                       Local phase wall-clock budget
  --search-max-retries N                             Search retries (default 2)
  --search-retry-base-delay-ms N                     Retry backoff base (default 200)
  --max-web-results N                                Web result cap
  --max-search-calls N                               Total web-search call cap
  --max-queries N                                    Decomposed query cap (default 20; 0 = unbounded)
  --max-local-sources N                              Local source cap
  --max-synthesis-sources N                          Sources admitted into synthesis
  --max-concepts N                                   Concept cap (default 5; 0 = unbounded)
  --max-findings N                                   Finding cap (default 20; 0 = unbounded)
  --brief <TEXT>                                     Explicit research brief (skips clarification)
  --collection <NAME>                                Create the item in this collection
  --tag <TAG>                                        Label the item (repeatable or comma-separated)
  --clarify                                          Ask a clarifying question (off by default)
  --no-clarify                                       Do not clarify, overriding research.clarify
  --use-local                                        Include local file sources
  --use-specs                                        Include spec documents as sources
  --use-low-relevance                                Keep low-relevance web hits
  --papers                                           Include scholarly-paper engines (excluded by default)
  --oa-enable                                        Force open-access recovery on
  --no-oa                                            Force open-access recovery off
  --url-cloak                                        Emit source URLs as defanged plain text
  --ignore-site-rules                                Do not read or apply robots.txt and agents.txt
  --site <SITES>                                     Keep web sources from these sites only (comma-
                                                     separated; a site covers its subdomains)
  --exclude-site <SITES>                             Drop web sources from these sites
  --prefer-sites                                     Favour the --site sites instead of keeping only them
  --evaluate                                         Append the self-evaluation scorecard
  --review-plan                                      Approve the search plan before searching

Deck flags (`deck <name>`, spec diffdeck):
  --from <YYYY-MM-DD>                                Older (baseline) report; pairs with the
                                                     next newer report when given alone
  --to <YYYY-MM-DD>                                  Newer (current) report; pairs with the
                                                     next older report when given alone
  --elements <list>                                  Restrict the deck to these elements
                                                     (comma-separated, any of:
                                                     {deck_elements_help})
  --include-old                                      Also slide elements with only unchanged items
  --out <path>                                       Write the deck to this path instead of
                                                     DECK-<YYYY-MM-DD>.md in the item directory
  --force                                            Overwrite an existing deck file
",
            deck_elements_help = deck_element_names()
        )
    }
}

/// The usage error `create` reports when no item name is given. Shared with
/// [`crate::ResearchRunRequest::from_invocation`], which maps it to
/// `InvocationParseError::MissingName`.
pub(crate) const CREATE_MISSING_NAME: &str = "`create` requires a research item name";

/// The `update` flags that consume the following token as their value.
const UPDATE_VALUE_FLAGS: &[&str] = &["--type", "--property"];

/// What `update` was given to turn a report into a tracker, or `None` for an
/// ordinary update.
///
/// # Arguments
/// * `research_type` - the `--type` value.
/// * `from` - the other options, which need `--type track`.
///
/// # Errors
/// A message naming the type an item cannot be changed to, or the flag that
/// does not fit.
pub fn track_from(
    research_type: Option<&str>,
    from: TrackFrom,
) -> Result<Option<TrackFrom>, String> {
    let properties = from.properties;
    // The same checks and the same cleaning as `create` has.
    let options =
        crate::recipe::recipe_options(research_type, &[], &properties, from.no_review, &[])
            .map_err(|refusal| refusal.to_string())?;
    match (research_type, options.kind) {
        (_, ResearchKind::Track) => Ok(Some(TrackFrom {
            properties: options.properties,
            no_review: options.no_review,
        })),
        (None, _) => Ok(None),
        (Some(_), kind @ (ResearchKind::Report | ResearchKind::Compare)) => Err(format!(
            "`update` cannot make a `{}` item: only `--type track` can be given, to turn a report \
             into a tracker",
            kind.as_str()
        )),
    }
}

/// The `deck` flags that consume the following token as their value.
///
/// [`ResearchCliCommand::first_positional`] skips a flag together with its value,
/// so the item name is never mistaken for an `--out` path or a date.
const DECK_VALUE_FLAGS: &[&str] = &["--from", "--to", "--elements", "--out"];

/// Every `/research` verb under its primary name, in the order completion
/// offers them (`resume` is `continue`'s alias and is left out).
pub const VERBS: &[&str] = &[
    "help",
    "create",
    "list",
    "show",
    "open",
    "search",
    "delete",
    "archive",
    "unarchive",
    "continue",
    "update",
    "cancel",
    "cluster",
    "export",
    "schedule",
    "unschedule",
    "ask",
    "plan",
    "collection",
    "extract",
    "move",
    "deck",
    "config",
    "reindex",
];

/// Every flag the `/research` verbs accept under its primary name: the one
/// table slash completion and the agent's command catalog offer (R-46), so
/// neither can drift from the parser again. Tests check that the parser
/// accepts each one and that it covers every `create` value flag.
pub const COMPLETION_FLAGS: &[&str] = &[
    // `create` value flags.
    "--from-url",
    "--from-file",
    "--iterations",
    "--depth",
    "--type",
    "--alternative",
    "--property",
    "--tier",
    "--mode",
    "--summarization-model",
    "--research-model",
    "--compression-model",
    "--final-report-model",
    "--max-concurrent-research-units",
    "--format",
    "--sources-dir",
    "--template",
    "--fetch-concurrency",
    "--local-concurrently",
    "--fetch-timeout-secs",
    "--web-phase-timeout-secs",
    "--web-time",
    "--local-phase-timeout-secs",
    "--search-max-retries",
    "--search-retry-base-delay-ms",
    "--max-web-results",
    "--max-search-calls",
    "--max-queries",
    "--chapter-count",
    "--max-local-sources",
    "--max-synthesis-sources",
    "--max-concepts",
    "--max-findings",
    "--age",
    "--brief",
    "--collection",
    "--tag",
    "--site",
    "--exclude-site",
    // `create` switches.
    "--no-review",
    "--use-local",
    "--use-specs",
    "--use-low-relevance",
    "--papers",
    "--oa-enable",
    "--no-oa",
    "--clarify",
    "--no-clarify",
    "--evaluate",
    "--review-plan",
    "--url-cloak",
    "--ignore-site-rules",
    "--prefer-sites",
    // The other verbs' flags.
    "--all",
    "--json",
    "--yes",
    "--message",
    "--force",
    "--from",
    "--to",
    "--elements",
    "--include-old",
    "--out",
    "--notify-always",
];

/// The other spellings a flag still parses under (R-45), kept out of
/// completion so it offers one name per option.
pub const FLAG_ALIASES: &[&str] = &[
    "--from-urls",
    "--from-files",
    "--fetch-concurrently",
    "--max-age",
];

/// One research lifecycle action and how each surface reaches it (R-55).
///
/// [`LIFECYCLE_ACTIONS`] is the parity table the docs' success measure names:
/// each surface's tests check their own column against it, so an action that
/// disappears from one surface fails that surface's test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleAction {
    /// The action, as the GUI labels it.
    pub action: &'static str,
    /// The `/research` verb, or `None` when the action has no command form.
    pub slash: Option<&'static str>,
    /// The HTTP `(method, path)`, or `None` when it has no route.
    pub http: Option<(&'static str, &'static str)>,
}

/// Every research lifecycle action, per surface (R-55).
///
/// Open folder has no command or route: it opens the item's folder in the
/// file manager of the machine the window runs on, which a typed command
/// and a remote HTTP client do not have.
pub const LIFECYCLE_ACTIONS: &[LifecycleAction] = &[
    LifecycleAction {
        action: "Cancel",
        slash: Some("cancel"),
        http: Some(("POST", "/research/{name}/cancel")),
    },
    LifecycleAction {
        action: "Delete",
        slash: Some("delete"),
        http: Some(("DELETE", "/research/{name}")),
    },
    LifecycleAction {
        action: "Archive",
        slash: Some("archive"),
        http: Some(("POST", "/research/{name}/archive")),
    },
    LifecycleAction {
        action: "Unarchive",
        slash: Some("unarchive"),
        http: Some(("POST", "/research/{name}/unarchive")),
    },
    LifecycleAction {
        action: "Continue",
        slash: Some("continue"),
        http: Some(("POST", "/research/{name}/continue")),
    },
    LifecycleAction {
        action: "Open folder",
        slash: None,
        http: None,
    },
];

/// The switches that `cdmn research create` takes for the run of the program and
/// not for the item: how it prints, asks and starts. A recorded command can hold
/// them, and a replay leaves them out.
pub const PROGRAM_SWITCHES: &[&str] = &[
    "--json",
    "--log",
    "--yes",
    "--no-prompt",
    "--dry-run",
    "--wire-matrix",
    "--no-git-context",
    "--no-readme-context",
    "--no-tui",
    "--gui",
];

/// As [`PROGRAM_SWITCHES`], for the flags that take a value.
pub const PROGRAM_VALUE_FLAGS: &[&str] = &[
    "--model",
    "--agent",
    "--log-level",
    "--config",
    "--maxsteps",
];

/// `create` flags whose next token is their value rather than a positional.
#[doc(hidden)]
pub const CREATE_VALUE_FLAGS: &[&str] = &[
    "--from-url",
    "--from-urls",
    "--from-file",
    "--from-files",
    "--iterations",
    "--depth",
    "--type",
    "--alternative",
    "--property",
    "--tier",
    "--mode",
    "--summarization-model",
    "--research-model",
    "--compression-model",
    "--final-report-model",
    "--max-concurrent-research-units",
    "--format",
    "--sources-dir",
    "--template",
    "--fetch-concurrency",
    "--fetch-concurrently",
    "--local-concurrently",
    "--fetch-timeout-secs",
    "--web-phase-timeout-secs",
    "--web-time",
    "--local-phase-timeout-secs",
    "--search-max-retries",
    "--search-retry-base-delay-ms",
    "--max-web-results",
    "--max-search-calls",
    "--max-queries",
    "--chapter-count",
    "--max-local-sources",
    "--max-synthesis-sources",
    "--max-concepts",
    "--max-findings",
    "--age",
    "--max-age",
    "--brief",
    "--collection",
    "--tag",
    "--site",
    "--exclude-site",
];

/// The verb and item name a `/research` run command names, read even when the
/// command does not parse.
///
/// A run refused for an unusable option still has a target, and a frontend
/// reports the refusal on that run's card rather than as a loose message. Only
/// the verbs that start a run (`create`, `continue`, `update`, `cluster`,
/// `deck`) have one; the name is the first positional after the verb, skipping
/// the values of that verb's value flags, exactly as the parser reads it.
///
/// # Arguments
///
/// * `input` - the arguments after `/research`, as typed.
///
/// # Returns
///
/// `(verb, name)`, or `None` for a verb that starts no run or a command that
/// names no item.
#[must_use]
pub fn run_target(input: &str) -> Option<(&'static str, String)> {
    let (tokens, _) = split_args(input);
    let args: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let (verb, value_flags): (&'static str, &[&str]) = match *args.first()? {
        "create" => ("create", CREATE_VALUE_FLAGS),
        "continue" => ("continue", &["--message"]),
        "update" => ("update", UPDATE_VALUE_FLAGS),
        "cluster" => ("cluster", &[]),
        "deck" => ("deck", DECK_VALUE_FLAGS),
        _ => return None,
    };
    ResearchCliCommand::first_positional(&args[1..], value_flags).map(|name| (verb, name))
}

/// Validate one `--from` / `--to` value against the `YYYY-MM-DD` stamp form.
///
/// Returns the stamp unchanged when it is a real date and an FR-020 refusal
/// message naming the flag and the accepted form otherwise.
///
/// The **shape** is checked before the date is parsed: `chrono`'s `%Y-%m-%d`
/// accepts an unpadded `2025-1-5`, which is not the stamp form a report file
/// carries (`RESEARCH-<YYYY-MM-DD>.md`), so a padded `NNNN-NN-NN` digit mask is
/// required first. A well-formed but impossible date (`2025-04-31`) then fails
/// the parse, because it names no day and therefore no report.
fn validate_deck_stamp(flag: &str, value: &str) -> Result<String, String> {
    let padded = value.len() == 10
        && value
            .as_bytes()
            .iter()
            .enumerate()
            .all(|(idx, byte)| match idx {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            });
    if padded && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
        return Ok(value.to_string());
    }
    Err(format!(
        "{flag} {value}: expected a report date in YYYY-MM-DD form"
    ))
}

/// Parse a `--elements <list>` value into the six deck elements (FR-014).
///
/// The list is comma-separated; every entry is matched with
/// [`DeckElement::from_name`], which is case-insensitive and accepts both the
/// element label (`Cross-References`) and the report heading
/// (`In-Project Cross-References`, `Top 10 Implications`). The result is
/// deduplicated and ordered by the FR-003 element precedence, so the filter can
/// never reorder the slides.
///
/// # Errors
///
/// Returns a refusal message naming the offending value and the accepted names
/// when the list is empty, holds an empty entry, or holds an unknown name.
fn parse_deck_elements(value: &str) -> Result<Vec<DeckElement>, String> {
    let mut selected: Vec<DeckElement> = Vec::new();
    for entry in value.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            return Err(format!(
                "--elements {value}: expected a comma-separated list of element names, \
                 empty entry found"
            ));
        }
        match DeckElement::from_name(entry) {
            Some(element) => {
                if !selected.contains(&element) {
                    selected.push(element);
                }
            }
            None => {
                return Err(format!(
                    "--elements {value}: '{entry}' is not an element name; accepted values: {}",
                    deck_element_names()
                ));
            }
        }
    }
    if selected.is_empty() {
        return Err(format!(
            "--elements requires at least one element name; accepted values: {}",
            deck_element_names()
        ));
    }
    selected.sort();
    Ok(selected)
}

/// The accepted `--elements` names, in FR-003 precedence order, as one
/// comma-separated string for a help line or a refusal message.
///
/// The TUI catalogue and `/research help` advertise this same list, so the
/// parser's accepted set and the advertised set cannot drift.
#[must_use]
pub fn deck_element_names() -> String {
    DeckElement::ALL
        .iter()
        .map(|element| element.label())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Split a command line into tokens, respecting double-quoted strings.
///
/// Returns the tokens and, for each one, whether the line quoted it - recorded
/// parsing reads a quoted token as a literal rather than as a flag.
fn split_args(input: &str) -> (Vec<String>, Vec<bool>) {
    split_tokens(input, false)
}

/// Split a *recorded* invocation for replay (`research update`).
///
/// A recorded line is written from values rather than typed, so it also
/// understands `\"` and `\\` inside a quoted token: the two characters a value
/// may itself hold, which the typed form has no way to express.
fn split_recorded(input: &str) -> (Vec<String>, Vec<bool>) {
    split_tokens(input, true)
}

/// Split each unquoted `--flag=value` token of a recorded invocation into
/// `--flag` and `value`.
///
/// clap accepts the `=` form, so a CLI-recorded argv can hold it; the replay
/// parser reads flags and values as separate tokens. `--clarify=true` and
/// `--clarify=false` become the `--clarify` / `--no-clarify` switches, since
/// the replay grammar has no boolean value for that flag.
///
/// # Arguments
/// * `split` - the tokens and their quoted flags from [`split_recorded`].
///
/// # Returns
/// The expanded tokens and quoted flags; a split-off value is not quoted.
fn expand_equals_flags((tokens, quoted): (Vec<String>, Vec<bool>)) -> (Vec<String>, Vec<bool>) {
    let mut out_tokens = Vec::with_capacity(tokens.len());
    let mut out_quoted = Vec::with_capacity(quoted.len());
    for (token, was_quoted) in tokens.into_iter().zip(quoted) {
        let split = (!was_quoted && token.starts_with("--"))
            .then(|| token.split_once('='))
            .flatten();
        match split {
            Some(("--clarify", "true")) => out_tokens.push("--clarify".to_string()),
            Some(("--clarify", "false")) => out_tokens.push("--no-clarify".to_string()),
            Some((flag, value)) => {
                out_tokens.push(flag.to_string());
                out_quoted.push(false);
                out_tokens.push(value.to_string());
            }
            None => out_tokens.push(token),
        }
        out_quoted.push(was_quoted);
    }
    (out_tokens, out_quoted)
}

/// Quote `value` as one token of a recorded invocation.
///
/// The inverse of the replay tokenizer: the value is wrapped in double quotes
/// with `"` and `\` escaped, so spaces, quotes and backslashes in a topic,
/// path or URL survive `research update` / `PUT /research/{name}` replay.
///
/// # Arguments
/// * `value` - the raw value to record.
///
/// # Returns
/// The quoted token.
#[must_use]
pub fn quote_recorded_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if matches!(ch, '"' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// The `/research` line to record for a typed command, so that replaying it
/// gives the values the typed line gave.
///
/// Typed input has no escapes, but the replay tokenizer reads `\"` and `\\`
/// as escapes. A line holding neither a quote nor a backslash reads the same
/// both ways and is recorded as typed; any other is rewritten from its
/// tokens.
///
/// # Arguments
/// * `args` - what was typed after `/research`.
///
/// # Returns
/// The line, with its `/research ` prefix.
#[must_use]
pub fn recorded_slash_invocation(args: &str) -> String {
    if !args.contains(['"', '\\']) {
        return format!("/research {args}");
    }
    let (tokens, _) = split_args(args);
    let words: Vec<String> = tokens
        .into_iter()
        .map(|token| {
            if token.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\') {
                quote_recorded_value(&token)
            } else {
                token
            }
        })
        .collect();
    format!("/research {}", words.join(" "))
}

/// Whether every `"` of `input` that opens a quoted value has one that closes
/// it. With `escapes`, a `\"` is part of a value.
fn quotes_are_closed(input: &str, escapes: bool) -> bool {
    let mut open = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if escapes => {
                chars.next_if(|next| matches!(next, '"' | '\\'));
            }
            '"' => open = !open,
            _ => {}
        }
    }
    !open
}

/// Split `input` into tokens and quoted flags.
///
/// # Arguments
///
/// * `input` - the command line, without any leading `/research`.
/// * `escapes` - whether `\"` and `\\` stand for a literal quote and backslash.
fn split_tokens(input: &str, escapes: bool) -> (Vec<String>, Vec<bool>) {
    let mut tokens = Vec::new();
    let mut quoted = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut was_quoted = false;
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if escapes && matches!(chars.clone().next(), Some('"' | '\\')) => {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            }
            '"' => {
                in_quotes = !in_quotes;
                was_quoted = true;
            }
            ' ' | '\t' if !in_quotes => {
                // A recorded `""` is an empty value, not nothing: dropping it
                // would hand the value slot to the next flag.
                if !current.is_empty() || (escapes && was_quoted) {
                    tokens.push(std::mem::take(&mut current));
                    quoted.push(was_quoted);
                }
                was_quoted = false;
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() || (escapes && was_quoted) {
        tokens.push(current);
        quoted.push(was_quoted);
    }
    (tokens, quoted)
}

/// Render a list of research items as a fixed-width human-readable table.
///
/// Each tuple is `(name, title, topic, status, created, modified)`. Long
/// fields are truncated to their column width so rows stay aligned. Use
/// [`render_list_output_json`] for machine-readable output.
#[must_use]
pub fn render_list_output(items: &[(String, String, String, String, String, String)]) -> String {
    if items.is_empty() {
        return "(no research items)\n".to_string();
    }
    let mut out = String::new();
    out.push_str(&format!(
        "{:<22} {:<32} {:<11} {:<24} {:<24}\n",
        "NAME", "TITLE", "STATUS", "CREATED", "MODIFIED"
    ));
    out.push_str(&"-".repeat(120));
    out.push('\n');
    for (name, title, _topic, status, created, modified) in items {
        out.push_str(&format!(
            "{:<22} {:<32} {:<11} {:<24} {:<24}\n",
            codemason_types::strutil::truncate_chars(name, 22),
            codemason_types::strutil::truncate_chars(title, 32),
            codemason_types::strutil::truncate_chars(status, 11),
            codemason_types::strutil::truncate_chars(created, 24),
            codemason_types::strutil::truncate_chars(modified, 24),
        ));
    }
    out
}

/// Render a list of research items as a JSON array (one object per item).
///
/// Each tuple is `(name, title, topic, status, created, modified)`.
#[must_use]
pub fn render_list_output_json(
    items: &[(String, String, String, String, String, String)],
) -> String {
    let rows: Vec<serde_json::Value> = items
        .iter()
        .map(|(name, title, topic, status, created, modified)| {
            serde_json::json!({
                "name": name,
                "title": title,
                "topic": topic,
                "status": status,
                "created": created,
                "modified": modified,
            })
        })
        .collect();
    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string())
}

/// Render search results as a human-readable bullet list.
///
/// Each tuple is `(name, title, snippet)`. Use [`render_search_output_json`]
/// for machine-readable output.
#[must_use]
pub fn render_search_output(results: &[(String, String, String)]) -> String {
    let mut out = String::new();
    for (name, title, snippet) in results {
        out.push_str(&format!("* {name} - {title}\n    {snippet}\n"));
    }
    if out.is_empty() {
        out.push_str("(no matches)\n");
    }
    out
}

/// Render search results as a JSON array.
///
/// Each tuple is `(name, title, snippet, path)`.
#[must_use]
pub fn render_search_output_json(results: &[(String, String, String, String)]) -> String {
    let rows: Vec<serde_json::Value> = results
        .iter()
        .map(|(name, title, snippet, path)| {
            serde_json::json!({
                "name": name,
                "title": title,
                "snippet": snippet,
                "path": path,
            })
        })
        .collect();
    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string())
}

/// Render a single research item as a JSON object.
#[must_use]
pub fn render_show_output_json(
    name: &str,
    title: &str,
    topic: &str,
    status: &str,
    created: &str,
    modified: &str,
    sources: &[(String, String, String, String, Option<String>)],
) -> String {
    let sources_json: Vec<serde_json::Value> = sources
        .iter()
        .map(|(id, url, title, kind, preview)| {
            let mut obj = serde_json::json!({
                "id": id,
                "url": url,
                "title": title,
                "kind": kind,
            });
            if let Some(p) = preview {
                obj["preview"] = serde_json::json!(p);
            }
            obj
        })
        .collect();
    serde_json::to_string(&serde_json::json!({
        "name": name,
        "title": title,
        "topic": topic,
        "status": status,
        "created": created,
        "modified": modified,
        "sources": sources_json,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// Build the `(id, url, title, kind, preview)` source rows consumed by
/// [`render_show_output`] and [`render_show_output_json`].
///
/// `id` is the 1-based position of the source in the item, `kind` is the
/// source's own type (`web`, `spec`, a local kind, ...), and `preview` is the
/// open-access recovery note when one exists. Shared by the CLI and the TUI so
/// both `show` surfaces label sources identically.
#[must_use]
pub fn show_source_rows(
    sources: &[crate::source::Source],
) -> Vec<(String, String, String, String, Option<String>)> {
    sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            (
                (index + 1).to_string(),
                source.path_or_url().to_string(),
                source.title().to_string(),
                source.type_str().to_string(),
                source.oa_recovery_note(),
            )
        })
        .collect()
}

/// Pretty-print a research item (T-034: `codemason research show`).
#[must_use]
pub fn render_show_output(
    name: &str,
    title: &str,
    topic: &str,
    status: &str,
    created: &str,
    modified: &str,
    sources: &[(String, String, String, String, Option<String>)],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("Research item: {name}\n"));
    out.push_str(&format!("Title:         {title}\n"));
    out.push_str(&format!("Topic:         {topic}\n"));
    out.push_str(&format!("Status:        {status}\n"));
    out.push_str(&format!("Created:       {created}\n"));
    out.push_str(&format!("Modified:      {modified}\n"));
    out.push_str("Sources:\n");
    for (id, url, title, kind, preview) in sources {
        out.push_str(&format!("  [{kind}] {id}: {title} ({url})\n"));
        if let Some(p) = preview {
            out.push_str(&format!("    preview: {p}\n"));
        }
    }
    out
}

/// Convert a [`SessionEvent`](crate::session::SessionEvent) into a compact JSON
/// object with a `kind`/`payload` shape.
#[must_use]
pub fn session_event_json(event: &crate::session::SessionEvent) -> String {
    use crate::session::{AnalysisEvent, SessionEvent, SynthesisEvent};
    let (kind, payload) = match event {
        SessionEvent::Phase { phase } => ("phase", serde_json::json!({ "phase": phase.as_str() })),
        SessionEvent::QueriesDecomposed { queries } => {
            ("queries", serde_json::json!({ "queries": queries }))
        }
        SessionEvent::WebQuerySearched { query } => {
            ("query_searched", serde_json::json!({ "query": query }))
        }
        SessionEvent::WebCaptured {
            url,
            title,
            search_tool,
            search_engine,
            body_preview,
            language,
            oa_recovery,
            media_type,
        } => (
            "web_captured",
            serde_json::json!({
                "url": url,
                "title": title,
                "search_tool": search_tool,
                "search_engine": search_engine,
                "body_preview": body_preview,
                "language": language,
                "oa_recovery": oa_recovery,
                "media_type": media_type,
            }),
        ),
        SessionEvent::WebSearchFailed { error } => {
            ("web_search_failed", serde_json::json!({ "error": error }))
        }
        SessionEvent::WebFetchFailed { url, error } => (
            "web_fetch_failed",
            serde_json::json!({ "url": url, "error": error }),
        ),
        SessionEvent::WebPageRefused { url, kind, reason } => (
            "web_page_refused",
            serde_json::json!({ "url": url, "kind": kind, "reason": reason }),
        ),
        SessionEvent::WebSourceExcluded { url, reason } => (
            "web_source_excluded",
            serde_json::json!({ "url": url, "reason": reason }),
        ),
        SessionEvent::FromUrlBodyPreview { url, body_preview } => (
            "from_url_body_preview",
            serde_json::json!({ "url": url, "body_preview": body_preview }),
        ),
        SessionEvent::FromFileBodyPreview { path, body_preview } => (
            "from_file_body_preview",
            serde_json::json!({ "path": path, "body_preview": body_preview }),
        ),
        SessionEvent::LocalCaptured { path, score } => (
            "local_captured",
            serde_json::json!({ "path": path, "score": score }),
        ),
        SessionEvent::SpecCaptured { spec_id } => {
            ("spec_captured", serde_json::json!({ "spec_id": spec_id }))
        }
        SessionEvent::SourceFailed { source, error } => (
            "source_failed",
            serde_json::json!({ "source": source, "error": error }),
        ),
        SessionEvent::NeedsClarification { question } => (
            "needs_clarification",
            serde_json::json!({ "question": question }),
        ),
        SessionEvent::PlanUpdated { sub_questions } => (
            "plan_updated",
            serde_json::json!({ "sub_questions": sub_questions }),
        ),
        SessionEvent::SubQuestionStatusChanged { id, status } => (
            "sub_question_status_changed",
            serde_json::json!({ "id": id, "status": status }),
        ),
        SessionEvent::VerificationResult { passed, issues } => (
            "verification_result",
            serde_json::json!({ "passed": passed, "issues": issues }),
        ),
        SessionEvent::IterationCompleted { iteration, score } => (
            "iteration_completed",
            serde_json::json!({ "iteration": iteration, "score": score }),
        ),
        SessionEvent::FollowUpQueries { queries } => (
            "follow_up_queries",
            serde_json::json!({ "queries": queries }),
        ),
        SessionEvent::Analysis(AnalysisEvent::EvidenceDigest { digest }) => {
            ("evidence_digest", serde_json::json!({ "digest": digest }))
        }
        SessionEvent::Analysis(AnalysisEvent::CorpusCritic { report }) => {
            ("corpus_critic", serde_json::json!({ "report": report }))
        }
        SessionEvent::Analysis(AnalysisEvent::GapFetch { result }) => {
            ("gap_fetch", serde_json::json!({ "result": result }))
        }
        SessionEvent::Analysis(AnalysisEvent::TripleDraft { draft }) => {
            ("triple_draft", serde_json::json!({ "draft": draft }))
        }
        SessionEvent::Analysis(AnalysisEvent::ContradictionGraph {
            edges,
            sources_scanned,
        }) => (
            "contradiction_graph",
            serde_json::json!({
                "edges": edges,
                "sources_scanned": sources_scanned,
            }),
        ),
        SessionEvent::Analysis(AnalysisEvent::LociAnalysis {
            loci,
            sources_scanned,
        }) => (
            "loci_analysis",
            serde_json::json!({
                "loci": loci,
                "sources_scanned": sources_scanned,              }),
        ),
        SessionEvent::Analysis(AnalysisEvent::DepthInvestigation { investigations }) => (
            "depth_investigation",
            serde_json::json!({ "investigations": investigations }),
        ),
        SessionEvent::Analysis(AnalysisEvent::CrossLocusReconcile { reconcile }) => (
            "cross_locus_reconcile",
            serde_json::json!({ "reconcile": reconcile }),
        ),
        SessionEvent::Analysis(AnalysisEvent::SourceTensions { tensions }) => (
            "source_tensions",
            serde_json::json!({ "tensions": tensions }),
        ),
        SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult { outcome, detail }) => (
            "synthesize_result",
            serde_json::json!({
                "outcome": outcome.as_str(),
                "detail": detail,
            }),
        ),
        SessionEvent::Synthesis(SynthesisEvent::SynthesisAudit { audit }) => {
            ("synthesis_audit", serde_json::json!({ "audit": audit }))
        }
        SessionEvent::Synthesis(SynthesisEvent::CriticResult { score, gaps }) => (
            "critic_result",
            serde_json::json!({ "score": score, "gaps": gaps }),
        ),
        SessionEvent::Synthesis(SynthesisEvent::SurgicalPatch { result }) => {
            ("surgical_patch", serde_json::json!({ "result": result }))
        }
        SessionEvent::Synthesis(SynthesisEvent::CiteCheck { result }) => {
            ("citation_check", serde_json::json!({ "result": result }))
        }
        SessionEvent::Synthesis(SynthesisEvent::Polish { result }) => {
            ("polish", serde_json::json!({ "result": result }))
        }
        SessionEvent::Synthesis(SynthesisEvent::ReadabilityAudit { result }) => {
            ("readability_audit", serde_json::json!({ "result": result }))
        }
        SessionEvent::Synthesis(SynthesisEvent::Evaluation { scorecard }) => (
            "evaluation_scorecard",
            serde_json::json!({
                "quality": scorecard.quality,
                "relevance": scorecard.relevance,
                "groundedness": scorecard.groundedness,
                "completeness": scorecard.completeness,
                "structure": scorecard.structure,
                "overall": scorecard.overall,
                "rationale": scorecard.rationale,
                "error": scorecard.error,
            }),
        ),
        SessionEvent::Done {
            total_sources,
            pdf_count,
            youtube_count,
            excluded_count,
        } => (
            "done",
            serde_json::json!({
                "total_sources": total_sources,
                "pdf_count": pdf_count,
                "youtube_count": youtube_count,
                "excluded_count": excluded_count,
            }),
        ),
        SessionEvent::RunStep {
            step,
            status,
            detail,
        } => (
            "run_step",
            serde_json::json!({ "step": step, "status": status, "detail": detail }),
        ),
        SessionEvent::TierDone {
            completed,
            skipped,
            failed,
        } => (
            "tier_done",
            serde_json::json!({
                "completed": completed,
                "skipped": skipped,
                "failed": failed,
            }),
        ),
        SessionEvent::SupervisorPlanUpdated { sub_topics } => (
            "supervisor_plan_updated",
            serde_json::json!({ "sub_topics": sub_topics }),
        ),
        SessionEvent::CompetitiveEntities {
            entities,
            criteria,
            inferred,
        } => (
            "competitive_entities",
            serde_json::json!({
                "entities": entities,
                "criteria": criteria,
                "inferred": inferred,
            }),
        ),
        SessionEvent::ResearcherSpawned { id, sub_topic } => (
            "researcher_spawned",
            serde_json::json!({ "id": id, "sub_topic": sub_topic }),
        ),
        SessionEvent::ResearcherProgress {
            id,
            status,
            detail,
            sources_found,
        } => (
            "researcher_progress",
            serde_json::json!({
                "id": id,
                "status": status,
                "detail": detail,
                "sources_found": sources_found,
            }),
        ),
        SessionEvent::ResearcherNote { id, note } => (
            "researcher_note",
            serde_json::json!({ "id": id, "note": note }),
        ),
        SessionEvent::ResearcherCompleted { id, summary } => (
            "researcher_completed",
            serde_json::json!({ "id": id, "summary": summary }),
        ),
        SessionEvent::SupervisorMerged { findings_count } => (
            "supervisor_merged",
            serde_json::json!({ "findings_count": findings_count }),
        ),
        SessionEvent::ConfigSnapshot {
            mode,
            output_format,
            depth,
            iterations,
            tier,
            from_urls,
            from_files,
        } => (
            "config",
            serde_json::json!({
                "mode": mode,
                "output_format": output_format,
                "depth": depth,
                "iterations": iterations,
                "tier": tier,
                "from_urls": from_urls,
                "from_files": from_files,
            }),
        ),
        SessionEvent::Recipe(event) => ("recipe", serde_json::json!(event)),
    };
    serde_json::to_string(&serde_json::json!({
        "kind": kind,
        "payload": payload,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// Render a [`SessionEvent`](crate::session::SessionEvent) as a single
/// machine-readable JSON line on stdout (T-035). The prefix `codemason-research:`
/// makes the line easy to grep in a mixed transcript.
#[must_use]
pub fn render_session_event_json(event: &crate::session::SessionEvent) -> String {
    format!("codemason-research: {}", session_event_json(event))
}

/// Where a CLI run prints one session event (R-40b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliEventLine {
    /// The `codemason-research: {json}` line, on stdout (`--json`).
    Stdout(String),
    /// A short line for a person, on stderr (the default).
    Stderr(String),
}

/// Choose how a CLI run prints `event` (R-40b): with `json`, every event as
/// its JSON line on stdout for a pipe; otherwise a readable line on stderr
/// for the events a person follows a run by, and nothing for the rest, so
/// stdout keeps only the run's summary.
///
/// # Arguments
///
/// * `event` - the session event.
/// * `json` - whether the caller asked for the event stream (`--json`).
///
/// # Returns
///
/// The line to print and where, or `None` for an event a person need not see.
#[must_use]
pub fn render_session_event_cli(
    event: &crate::session::SessionEvent,
    json: bool,
) -> Option<CliEventLine> {
    if json {
        return Some(CliEventLine::Stdout(render_session_event_json(event)));
    }
    render_session_event_human(event).map(CliEventLine::Stderr)
}

/// A readable line for the session events that mark a run's progress
/// (R-40b): each phase, the planned and searched web queries, a failed step,
/// what the run does not do as asked, a question the run needs answered, and the final source count.
///
/// # Returns
///
/// The line, or `None` for the many per-source and internal events.
#[must_use]
pub fn render_session_event_human(event: &crate::session::SessionEvent) -> Option<String> {
    use crate::recipe::RecipeEvent;
    use crate::session::SessionEvent;
    match event {
        SessionEvent::Phase { phase } => Some(format!("research: phase {}", phase.as_str())),
        SessionEvent::QueriesDecomposed { queries } => {
            Some(format!("research: {} web queries planned", queries.len()))
        }
        SessionEvent::WebQuerySearched { query } => Some(format!("research: searched \"{query}\"")),
        SessionEvent::RunStep {
            step,
            status,
            detail,
        } if status == "failed" => Some(match detail {
            Some(detail) => format!("research: step {step} failed: {detail}"),
            None => format!("research: step {step} failed"),
        }),
        SessionEvent::RunStep {
            step,
            status,
            detail,
        } if status == "dropped" => Some(format!(
            "research: not used: {}",
            detail.as_deref().unwrap_or(step)
        )),
        SessionEvent::NeedsClarification { question } => {
            Some(format!("research: needs clarification: {question}"))
        }
        SessionEvent::Done {
            total_sources,
            excluded_count,
            ..
        } => Some(format!(
            "research: gathered {total_sources} sources ({excluded_count} excluded)"
        )),
        // Per-source, per-step and internal detail: the JSON stream has it.
        SessionEvent::RunStep { .. }
        | SessionEvent::WebCaptured { .. }
        | SessionEvent::FromUrlBodyPreview { .. }
        | SessionEvent::FromFileBodyPreview { .. }
        | SessionEvent::LocalCaptured { .. }
        | SessionEvent::SpecCaptured { .. }
        | SessionEvent::WebSearchFailed { .. }
        | SessionEvent::WebFetchFailed { .. }
        | SessionEvent::WebPageRefused { .. }
        | SessionEvent::WebSourceExcluded { .. }
        | SessionEvent::SourceFailed { .. }
        | SessionEvent::PlanUpdated { .. }
        | SessionEvent::SubQuestionStatusChanged { .. }
        | SessionEvent::VerificationResult { .. }
        | SessionEvent::IterationCompleted { .. }
        | SessionEvent::FollowUpQueries { .. }
        | SessionEvent::Analysis(..)
        | SessionEvent::Synthesis(..)
        | SessionEvent::TierDone { .. }
        | SessionEvent::SupervisorPlanUpdated { .. }
        | SessionEvent::CompetitiveEntities { .. }
        | SessionEvent::ResearcherSpawned { .. }
        | SessionEvent::ResearcherProgress { .. }
        | SessionEvent::ResearcherNote { .. }
        | SessionEvent::ResearcherCompleted { .. }
        | SessionEvent::SupervisorMerged { .. }
        | SessionEvent::ConfigSnapshot { .. } => None,
        // A Report run's phases above already say where it is, so its stages
        // print nothing here.
        SessionEvent::Recipe(event) => match event {
            RecipeEvent::Now { text, .. } if !text.is_empty() => Some(format!("research: {text}")),
            RecipeEvent::Result { headline, .. } => Some(format!("research: {headline}")),
            RecipeEvent::Note { text } => Some(format!("research: {text}")),
            RecipeEvent::Now { .. }
            | RecipeEvent::Stages { .. }
            | RecipeEvent::Stage { .. }
            | RecipeEvent::Row { .. }
            | RecipeEvent::Tally { .. }
            | RecipeEvent::Plan { .. }
            | RecipeEvent::Question => None,
        },
    }
}

/// Render a completed deck run as the single machine-readable JSON line the
/// `codemason research` family prints (spec `diffdeck` T-011, FR-001).
///
/// The shape matches [`render_session_event_json`]: the `codemason-research: `
/// prefix plus `{"kind": ..., "payload": ...}`, so a consumer that already
/// parses the streaming research events reads a deck line with the same
/// `jq -R 'sub("^codemason-research: ";"") | fromjson'` pipeline.
///
/// The counts in the payload are the written deck's own
/// ([`crate::deck::DeckOutcome`]), so the line can never disagree with the file
/// on disk (FR-010), and `element_slides` is the list of element labels that
/// produced a slide in the FR-003 precedence order.
#[must_use]
pub fn render_deck_event_json(name: &str, outcome: &crate::deck::DeckOutcome) -> String {
    let payload = serde_json::json!({
        "name": name,
        "path": outcome.path.display().to_string(),
        "from": outcome.pair.older_label(),
        "to": outcome.pair.newer_label(),
        "no_changes": outcome.no_changes,
        "new": outcome.new_count,
        "added": outcome.added_count,
        "update": outcome.update_count,
        "old": outcome.old_count,
        "changes": outcome.change_count(),
        "element_slides": outcome
            .document
            .elements
            .iter()
            .map(|element| element.label())
            .collect::<Vec<_>>(),
        // FR-030: the second artifact, so a piped consumer can find the
        // presentation without parsing the human lines below.
        "pptx": match &outcome.pptx {
            crate::deck_pptx::DeckPptxOutcome::Unavailable => serde_json::Value::Null,
            crate::deck_pptx::DeckPptxOutcome::Written {
                path,
                slides,
                provider,
            } => serde_json::json!({
                "path": path.display().to_string(),
                "slides": slides,
                "provider": provider,
            }),
            crate::deck_pptx::DeckPptxOutcome::Failed { reason } => serde_json::json!({
                "error": reason,
            }),
        },
    });
    format!(
        "codemason-research: {}",
        serde_json::to_string(&serde_json::json!({
            "kind": "deck",
            "payload": payload,
        }))
        .unwrap_or_else(|_| "{}".to_string())
    )
}

/// Parse a `Depth` from a CLI `--depth` value. Returns `None` for unknown
/// values so the caller can decide whether to fall back to the default depth.
#[must_use]
pub fn parse_depth(s: &str) -> Option<Depth> {
    Depth::parse(s)
}

/// Parse a `Tier` from a CLI `--tier` value. Returns `None` for unknown values
/// so the caller can fall back to the default tier.
#[must_use]
pub fn parse_tier(s: &str) -> Option<Tier> {
    Tier::parse(s)
}

/// Parse a `ResearchMode` from a CLI `--mode` value. Returns `None` for unknown
/// values so the caller can fall back to the default mode.
#[must_use]
pub fn parse_mode(s: &str) -> Option<ResearchMode> {
    ResearchMode::parse(s)
}

#[cfg(test)]
#[path = "../tests/inline/cli_tests.rs"]
mod tests;
