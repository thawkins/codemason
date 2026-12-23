//! The `Research` menu's backend: the `/research create` option list, the
//! values a frontend's Create dialog hands over, and the items its List dialog
//! shows.
//!
//! Neither entry travels as command text: the frontend fills a
//! [`ResearchCreate`] and calls
//! [`App::research_create_from_menu`](crate::app::App::research_create_from_menu)
//! with the answer, and it reads [`research_index`] to draw the List dialog and
//! acts on a row through
//! [`App::research_update_from_menu`](crate::app::App::research_update_from_menu)
//! or [`App::research_open_from_menu`](crate::app::App::research_open_from_menu) -
//! the same backends the `/research` arms call, so the report, the status line
//! and the log entry are identical to a typed command's.
//!
//! [`research_index`] is the one place the List dialog's rows come from. It
//! reads what `/research list` reads: every item directory under the research
//! root, parsed from its report's frontmatter, newest first, with archived items
//! left out exactly as the command leaves them out without `--all`. Reading a
//! whole collection means opening every report, so it never runs on the frame
//! that opens the dialog:
//! [`App::open_research_list`](crate::app::App::open_research_list) runs it on
//! the blocking pool and the pass that applies the result
//! ([`App::poll_research_list`](crate::app::App::poll_research_list)) deposits it
//! as [`App::research_list_rows`](crate::app::App::research_list_rows), so the
//! dialog draws at once in its loading state and fills when the scan lands.
//!
//! [`CREATE_OPTIONS`] is the one place the option list lives: it is what a
//! dialog can draw (grouped by [`OptionSpec::group`]) and what
//! [`ResearchCreate::to_command`] reads, so a flag cannot be offered in a
//! dialog and then dropped on the way to the backend. The research type and its
//! names are fields of their own, because which of them a command may carry
//! depends on the type. An option's value is
//! a string in [`ResearchCreate`]'s value map: empty means "not given", so the
//! run's configured default applies exactly as it does when the flag is
//! omitted - which is the difference between a dialog and a form that silently
//! fills in its own defaults.
//!
//! The two positionals - the item name and the topic - are fields of their own
//! because `/research create` takes them before any flag, and the name has to
//! be a well-formed research name ([`valid_research_name`]) before the run can
//! start at all.
//!
//! Dependencies: `codemason-research` (the command the dialog builds, the
//! name rule, the `--age` span parser, the report's frontmatter and the report
//! file naming, and what a run costs), `codemason-config` (the limits a run
//! takes from the configuration), `chrono` (the time span's date).

/// The research export formats, re-exported for the GUI's Export menus.
pub use codemason_research::ExportFormat;
/// The research types, re-exported for the GUI's Create screen.
pub use codemason_research::ResearchKind;
/// The viewer of a report shows headings as plain text with it.
pub use codemason_research::document::without_escapes;

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Utc};
use codemason_research::cli::{ResearchCliCommand, parse_depth, parse_mode, parse_tier};
use codemason_research::io::pick_research_file_name;
use codemason_research::recipe::compare::distinct_names;
use codemason_research::recipe::track::MAX_DETAILS;
use codemason_research::run_config::{Depth, OutputFormat, ResearchMode, Tier};
use codemason_research::{
    AgeSpan, MAX_ALTERNATIVES, RecipeOptions, ResearchIo, ResearchItem, ResearchName,
    ResearchRunRequest, build_session_config,
};

/// How an option's value is written, which is also how it is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Free text, used verbatim.
    Text,
    /// Several values, each of which becomes its own flag occurrence: one per
    /// line, or several in one field separated by commas. A comma that belongs
    /// to a value is written `\,` and a literal backslash `\\`, so a URL such
    /// as `https://example.com/search?q=rust,async` or a file named
    /// `notes,2026.md` stays one value.
    Lines,
    /// A non-negative integer of the width the flag's field takes.
    Integer(Integer),
    /// One of a fixed set of names.
    Choice(Choice),
    /// A publication-age span such as `30d`, `6m` or `2y`.
    Age,
    /// A flag whose presence is the value (`--use-local`).
    Switch,
    /// Two flags for the two answers, neither of which leaves it to the
    /// configuration (`--oa-enable` / `--no-oa`).
    TriSwitch {
        /// The flag that forces the feature on.
        on: &'static str,
        /// The flag that forces the feature off.
        off: &'static str,
    },
}

/// The integer width a [`Kind::Integer`] option is parsed as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integer {
    /// A `u32` field.
    U32,
    /// A `u64` field.
    U64,
    /// A `usize` field.
    Usize,
}

impl Integer {
    /// Whether `raw` parses as this width, so a value the dialog accepts is
    /// one the command's own field can hold.
    #[must_use]
    pub fn accepts(self, raw: &str) -> bool {
        match self {
            Self::U32 => raw.parse::<u32>().is_ok(),
            Self::U64 => raw.parse::<u64>().is_ok(),
            Self::Usize => raw.parse::<usize>().is_ok(),
        }
    }
}

/// The enumerated options `/research create` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// `--depth shallow|standard|deep`.
    Depth,
    /// `--tier light|full|dissertation`.
    Tier,
    /// `--mode tiered|supervisor|competitive`.
    Mode,
    /// `--format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter`.
    Format,
}

impl Choice {
    /// The names this choice documents, in the order the help block lists them.
    #[must_use]
    pub const fn values(self) -> &'static [&'static str] {
        match self {
            Self::Depth => &["shallow", "standard", "deep"],
            Self::Tier => &["light", "full", "dissertation"],
            Self::Mode => &["tiered", "supervisor", "competitive"],
            Self::Format => &[
                "report",
                "executive-summary",
                "comparison-table",
                "source-bibliography",
                "imrad",
                "newsletter",
            ],
        }
    }

    /// The value a run uses when the flag is not given: the fallback
    /// `build_session_config` applies, not the enum's `#[default]` (they differ -
    /// an omitted `--depth` runs at `standard`, not at `Depth::default()`'s
    /// `shallow`).
    ///
    /// A dialog opens its dropdown on this value, so the field says what the run
    /// will do; it writes the option out only when the reader picks another
    /// value, so a field left on this one is the flag left out, exactly as a
    /// typed command omits it.
    ///
    /// Every fallback here stands on its own except `Self::Format`'s, which
    /// depends on the mode: read the value the other choices make with
    /// [`Choice::default_value_in`].
    #[must_use]
    pub const fn default_value(self) -> &'static str {
        match self {
            Self::Depth => Depth::Standard.as_str(),
            Self::Tier => Tier::Full.as_str(),
            Self::Mode => ResearchMode::Tiered.as_str(),
            Self::Format => OutputFormat::Report.as_str(),
        }
    }

    /// The value a run uses for this option when its flag is not given, as the
    /// values held for the other options make it.
    ///
    /// All of them but `--format` ignore the rest of the dialog. `--format`'s
    /// cannot: `build_session_config` makes `--mode competitive` imply
    /// `comparison-table` unless `--format` is given
    /// (`codemason_research::run_request`), so under competitive mode `report` is
    /// a value the reader can ask for rather than the default. Reading the fixed
    /// [`Choice::default_value`] there would both show a format the run will not
    /// produce and take an explicit `--format report` back as if it were the flag
    /// left out.
    ///
    /// # Arguments
    ///
    /// * `values` - the options the dialog holds, which is where the mode is.
    #[must_use]
    pub fn default_value_in(self, values: &ResearchCreate) -> &'static str {
        match self {
            Self::Format if mode_of(values) == ResearchMode::Competitive => {
                OutputFormat::ComparisonTable.as_str()
            }
            _ => self.default_value(),
        }
    }

    /// Whether `raw` names one of this choice's values.
    ///
    /// The command's own parsers decide, so every alias a typed `/research
    /// create` accepts (`tier` for `tiered`, `diss` for `dissertation`) is
    /// accepted here too, and the dialog never refuses a value the backend
    /// would take.
    #[must_use]
    pub fn accepts(self, raw: &str) -> bool {
        match self {
            Self::Depth => parse_depth(raw).is_some(),
            Self::Tier => parse_tier(raw).is_some(),
            Self::Mode => parse_mode(raw).is_some(),
            Self::Format => OutputFormat::parse(raw).is_some(),
        }
    }
}

/// The mode the values name, or the mode a run takes when `--mode` is not given,
/// resolved through the command's own parser so the format default answers the
/// mode the run will actually take.
///
/// # Arguments
///
/// * `values` - the options the dialog holds.
fn mode_of(values: &ResearchCreate) -> ResearchMode {
    let named = values.text("--mode").trim();
    let named = if named.is_empty() {
        Choice::Mode.default_value()
    } else {
        named
    };
    parse_mode(named).unwrap_or(ResearchMode::Tiered)
}

/// One option of `/research create`, as its dialog draws it and its command
/// writes it.
#[derive(Debug, Clone, Copy)]
pub struct OptionSpec {
    /// The flag itself, which is also the key of the value in
    /// [`ResearchCreate`]'s value map and the name an error message uses.
    pub flag: &'static str,
    /// The field's label, also its accessible name.
    pub label: &'static str,
    /// The supporting text under the field: what the option does, and the
    /// values it takes when it is not free text.
    pub hint: &'static str,
    /// The heading the dialog draws it under.
    pub group: &'static str,
    /// How the value is written and checked.
    pub kind: Kind,
}

impl OptionSpec {
    /// Why `raw` cannot be used for this option, or `None` when it can.
    ///
    /// A blank value is always usable: it is the option left out, so the run's
    /// configured default applies.
    #[must_use]
    pub fn error(&self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let accepted = match self.kind {
            Kind::Text | Kind::Lines | Kind::Switch | Kind::TriSwitch { .. } => true,
            Kind::Integer(integer) => integer.accepts(raw),
            Kind::Choice(choice) => choice.accepts(raw),
            Kind::Age => AgeSpan::parse(raw).is_ok(),
        };
        (!accepted).then(|| {
            format!(
                "invalid value for `{} {raw}`: {}",
                self.flag,
                self.expected()
            )
        })
    }

    /// What this option takes, for an error message.
    fn expected(&self) -> String {
        match self.kind {
            Kind::Text | Kind::Lines => "expected text".to_string(),
            Kind::Integer(_) => "expected an integer".to_string(),
            Kind::Choice(choice) => {
                format!("expected one of {}", choice.values().join(", "))
            }
            Kind::Age => "expected a span such as 30d, 6m or 2y".to_string(),
            Kind::Switch => "expected a switch".to_string(),
            Kind::TriSwitch { .. } => "expected on, off or unset".to_string(),
        }
    }
}

/// The heading of the options that shape the run itself.
pub const GROUP_RUN: &str = "Run";
/// The heading of the options that choose where sources come from.
pub const GROUP_SOURCES: &str = "Sources";
/// The heading of the options that name the models a run uses.
pub const GROUP_MODELS: &str = "Models";
/// The heading of the options that bound a run's work.
pub const GROUP_LIMITS: &str = "Limits";
/// The heading of the options that switch a behaviour on.
pub const GROUP_OPTIONS: &str = "Options";

/// The option groups, in the order a dialog draws them.
///
/// [`CREATE_OPTIONS`] is ordered to match, so a dialog that filters the list
/// by group draws every option of one group together, in the help block's
/// order.
pub const GROUPS: &[&str] = &[
    GROUP_RUN,
    GROUP_SOURCES,
    GROUP_MODELS,
    GROUP_LIMITS,
    GROUP_OPTIONS,
];

/// Every option `/research create` takes, in the order the dialog draws them.
///
/// The list is the help block's "Common create flags" in the same order, so a
/// reader comparing the two finds the same options in the same sequence. The
/// positionals (`<name>` and `[topic]`) are not here: they are
/// [`ResearchCreate::name`] and [`ResearchCreate::topic`].
pub const CREATE_OPTIONS: &[OptionSpec] = &[
    OptionSpec {
        flag: "--depth",
        label: "Depth",
        hint: "shallow: 1 pass, 2 sources a question, quickest; standard: 3 passes, 3 \
               sources; deep: 5 passes, 5 sources, slowest",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Depth),
    },
    OptionSpec {
        flag: "--tier",
        label: "Tier",
        hint: "light: quick draft and polish; full: all 16 pipeline steps; dissertation: \
               full plus a search pass per chapter",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Tier),
    },
    OptionSpec {
        flag: "--chapter-count",
        label: "Chapter count",
        hint: "Chapters a dissertation run searches (default 5, max 12)",
        group: GROUP_RUN,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--mode",
        label: "Mode",
        hint: "tiered: one adversarial pipeline; supervisor: parallel sub-topic \
               researchers; competitive: compares a set of entities",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Mode),
    },
    OptionSpec {
        flag: "--format",
        label: "Format",
        hint: "The shape of the written result: a full report, a short executive summary, \
               a comparison table, a bibliography, an IMRaD paper or a newsletter",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Format),
    },
    OptionSpec {
        flag: "--iterations",
        label: "Iterations",
        hint: "Gather-loop iteration budget",
        group: GROUP_RUN,
        kind: Kind::Integer(Integer::U32),
    },
    OptionSpec {
        flag: "--brief",
        label: "Brief",
        hint: "Explicit research brief (skips clarification)",
        group: GROUP_RUN,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--collection",
        label: "Collection",
        hint: "Create the item in this collection: its instructions, pinned sources and \
               defaults apply",
        group: GROUP_RUN,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--tag",
        label: "Tags",
        hint: "Labels for the item; separate several with commas",
        group: GROUP_RUN,
        kind: Kind::Lines,
    },
    OptionSpec {
        flag: "--from-url",
        label: "From URLs",
        hint: "Seed the run from these pages; separate several with commas, and write \\, for a comma inside one",
        group: GROUP_SOURCES,
        kind: Kind::Lines,
    },
    OptionSpec {
        flag: "--from-file",
        label: "From files",
        hint: "Seed the run from these documents; separate several with commas, and write \\, for a comma inside one",
        group: GROUP_SOURCES,
        kind: Kind::Lines,
    },
    OptionSpec {
        flag: "--sources-dir",
        label: "Sources directory",
        hint: "Extra local sources directory",
        group: GROUP_SOURCES,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--template",
        label: "Template",
        hint: "Output template override",
        group: GROUP_SOURCES,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--age",
        label: "Maximum source age",
        hint: "Reject web sources older than this span (30d, 6m, 2y)",
        group: GROUP_SOURCES,
        kind: Kind::Age,
    },
    OptionSpec {
        flag: "--site",
        label: "Only these sites",
        hint: "Keep web sources from these sites only (example.com, docs.rs); separate several with commas",
        group: GROUP_SOURCES,
        kind: Kind::Lines,
    },
    OptionSpec {
        flag: "--exclude-site",
        label: "Never these sites",
        hint: "Drop web sources from these sites; separate several with commas",
        group: GROUP_SOURCES,
        kind: Kind::Lines,
    },
    OptionSpec {
        flag: "--prefer-sites",
        label: "Prefer instead of restrict",
        hint: "Favour the sites above instead of keeping only them",
        group: GROUP_SOURCES,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--use-local",
        label: "Use local sources",
        hint: "Include local file sources",
        group: GROUP_SOURCES,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--use-specs",
        label: "Use specs",
        hint: "Include spec documents as sources",
        group: GROUP_SOURCES,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--use-low-relevance",
        label: "Use low-relevance sources",
        hint: "Keep web hits that would be filtered out",
        group: GROUP_SOURCES,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--papers",
        label: "Papers",
        hint: "Include scholarly-paper engines (excluded by default)",
        group: GROUP_SOURCES,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--oa-enable",
        label: "Open-access recovery",
        hint: "Leave it to the configuration, or force it on or off for this run",
        group: GROUP_SOURCES,
        kind: Kind::TriSwitch {
            on: "--oa-enable",
            off: "--no-oa",
        },
    },
    OptionSpec {
        flag: "--summarization-model",
        label: "Summarisation model",
        hint: "Per-page webpage summariser (<provider:model>)",
        group: GROUP_MODELS,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--research-model",
        label: "Research model",
        hint: "Sub-topic researcher model (<provider:model>)",
        group: GROUP_MODELS,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--compression-model",
        label: "Compression model",
        hint: "Intermediate-compression model (<provider:model>)",
        group: GROUP_MODELS,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--final-report-model",
        label: "Final-report model",
        hint: "Final-report writer model (<provider:model>)",
        group: GROUP_MODELS,
        kind: Kind::Text,
    },
    OptionSpec {
        flag: "--max-concurrent-research-units",
        label: "Concurrent research units",
        hint: "Parallel researcher cap (default 5)",
        group: GROUP_MODELS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--fetch-concurrency",
        label: "Fetch concurrency",
        hint: "Parallel page fetch cap (default 10)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--local-concurrently",
        label: "Local concurrency",
        hint: "Parallel local reads (default 8)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--fetch-timeout-secs",
        label: "Fetch timeout (secs)",
        hint: "Per-fetch timeout (default 30)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::U64),
    },
    OptionSpec {
        flag: "--web-phase-timeout-secs",
        label: "Web phase timeout (secs)",
        hint: "Web-gathering wall-clock budget",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::U64),
    },
    OptionSpec {
        flag: "--local-phase-timeout-secs",
        label: "Local phase timeout (secs)",
        hint: "Local-gathering wall-clock budget",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::U64),
    },
    OptionSpec {
        flag: "--search-max-retries",
        label: "Search retries",
        hint: "Retries for a failed sub-query search (default 2)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::U32),
    },
    OptionSpec {
        flag: "--search-retry-base-delay-ms",
        label: "Search retry backoff (ms)",
        hint: "Base delay for the first retry (default 200)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::U64),
    },
    OptionSpec {
        flag: "--max-web-results",
        label: "Maximum web results",
        hint: "Web result cap",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-search-calls",
        label: "Maximum search calls",
        hint: "Total web-search call cap",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-queries",
        label: "Maximum queries",
        hint: "Decomposed query cap (default 20; 0 = unbounded)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-local-sources",
        label: "Maximum local sources",
        hint: "Local source cap",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-synthesis-sources",
        label: "Maximum synthesis sources",
        hint: "Sources admitted into synthesis",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-concepts",
        label: "Maximum concepts",
        hint: "Concept cap (default 5; 0 = unbounded)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--max-findings",
        label: "Maximum findings",
        hint: "Finding cap (default 20; 0 = unbounded)",
        group: GROUP_LIMITS,
        kind: Kind::Integer(Integer::Usize),
    },
    OptionSpec {
        flag: "--clarify",
        label: "Clarify first",
        hint: "Leave it to the configuration (research.clarify, off by default), or force \
               a clarifying question on or off for this run",
        group: GROUP_OPTIONS,
        // Three answers, so an explicit Off can override `research.clarify`
        // (PR 244 review).
        kind: Kind::TriSwitch {
            on: "--clarify",
            off: "--no-clarify",
        },
    },
    OptionSpec {
        flag: "--review-plan",
        label: "Review the plan before searching",
        hint: "Show the search queries for editing and approval before any web search",
        group: GROUP_OPTIONS,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--evaluate",
        label: "Evaluate",
        hint: "Append the self-evaluation scorecard",
        group: GROUP_OPTIONS,
        kind: Kind::Switch,
    },
    OptionSpec {
        flag: "--url-cloak",
        label: "Cloak URLs",
        hint: "Emit source URLs as defanged plain text",
        group: GROUP_OPTIONS,
        kind: Kind::Switch,
    },
];

/// The [`OptionSpec`] whose flag is `flag`.
///
/// # Arguments
///
/// * `flag` - the flag, with its leading `--`.
///
/// # Returns
///
/// The spec, or `None` for a flag [`CREATE_OPTIONS`] does not hold.
#[must_use]
pub fn option(flag: &str) -> Option<&'static OptionSpec> {
    CREATE_OPTIONS.iter().find(|spec| spec.flag == flag)
}

/// Whether `name` is one `/research create` would accept as an item name.
///
/// # Arguments
///
/// * `name` - the text of the dialog's name field.
///
/// # Returns
///
/// `true` when the name is a well-formed research name.
#[must_use]
pub fn valid_research_name(name: &str) -> bool {
    ResearchName::try_new(name.trim()).is_ok()
}

/// The closed-set options that shape a run most (R-36), which a form can leave
/// out of [`ResearchCreate::group_status`] when it shows them elsewhere.
pub const PRIMARY_OPTIONS: &[&str] = &["--depth", "--tier", "--mode", "--format"];

/// A research name suggested from `topic` (R-36): its words, lowercase, joined
/// by `-`, cut to the name rule's 64 characters.
///
/// The result always passes [`valid_research_name`] when the topic has at
/// least one ASCII letter or digit: a name that would start with a digit is
/// prefixed `r-`, and one shorter than three characters is padded with
/// `-run`. A topic with neither gives an empty suggestion.
///
/// # Arguments
///
/// * `topic` - the topic typed so far.
///
/// # Returns
///
/// The suggested name, or `""` when the topic suggests none.
#[must_use]
pub fn suggest_research_name(topic: &str) -> String {
    let words: Vec<String> = topic
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if words.is_empty() {
        return String::new();
    }
    let mut name = words.join("-");
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert_str(0, "r-");
    }
    if name.len() < 3 {
        name.push_str("-run");
    }
    name.truncate(64);
    name.trim_end_matches('-').to_string()
}

/// What the Create dialog shows beside its fields (R-36): the models a model
/// option can be set to, and the value each option takes when left blank.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreateContext {
    /// The `research` section of the loaded configuration, which sets what the
    /// screen does not ask for.
    pub research: codemason_config::ResearchConfig,
}

impl CreateContext {
    /// What the run that `create` starts can cost, in one line.
    ///
    /// The line is made from the settings the run itself resolves, so it
    /// follows the configured limits. An `--age` that is not a span yet does
    /// not matter here.
    ///
    /// # Arguments
    ///
    /// * `create` - the values typed so far.
    #[must_use]
    pub fn cost_line(&self, create: &ResearchCreate) -> String {
        let text = |flag| optional(create.text(flag).trim());
        let request = ResearchRunRequest {
            topic: create.topic.trim().to_string(),
            depth: text("--depth"),
            use_local: create.sends_project_files(),
            recipe: RecipeOptions {
                kind: create.kind,
                alternatives: create.sent_alternatives().to_vec(),
                properties: create.sent_properties().to_vec(),
                ..RecipeOptions::default()
            },
            ..ResearchRunRequest::default()
        };
        let mut config = codemason_config::Config::default();
        config.research = self.research.clone();
        codemason_research::cost_line(&build_session_config(&request, Some(&config)))
    }
}

/// The line under the time span: the date the run counts back to.
///
/// # Arguments
///
/// * `span` - the `--age` value as typed.
/// * `now` - when the run would start.
///
/// # Errors
///
/// The span parser's own message for a value that names no span.
pub fn cutoff_line(span: &str, now: DateTime<Utc>) -> Result<String, String> {
    let span = AgeSpan::parse(span).map_err(|error| error.to_string())?;
    let oldest = span.oldest_allowed(now);
    // A span longer than the calendar reaches back before the year 1.
    let reach = if oldest.year() < 1 {
        "Pages of any age".to_string()
    } else {
        format!("Since {}", oldest.format("%-d %B %Y"))
    };
    Ok(format!("{reach}. Pages without a date are left out."))
}

/// The research type the words of `topic` hint at, if any.
///
/// A short list of plain phrases, matched as whole words, so "best" is not
/// found in "asbestos". It is a hint for a person who can ignore it, so it
/// stays silent where the words have a common other meaning ("best
/// practices", "race track").
///
/// # Arguments
///
/// * `topic` - the topic as typed so far.
///
/// # Returns
///
/// [`ResearchKind::Compare`], [`ResearchKind::Track`], or `None` when the words
/// hint at neither.
#[must_use]
pub fn suggest_kind(topic: &str) -> Option<ResearchKind> {
    let topic = topic.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<&str> = topic
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .collect();
    let word = |at: usize| words.get(at).copied().unwrap_or("");
    // What the topic asks for first says more than a word further on.
    match (word(0), word(1), word(2)) {
        ("compare" | "comparison", ..) => return Some(ResearchKind::Compare),
        ("track" | "tracking" | "monitor", ..)
        | ("what's" | "whats", "new" | "changed", _)
        | ("what", "is", "new")
        | ("what", "has", "changed")
        | ("changes" | "updates", "to" | "in", _) => return Some(ResearchKind::Track),
        _ => {}
    }
    let compares = (0..words.len()).any(|at| match word(at) {
        "comparison" | "versus" => true,
        "vs" => at > 0 && at + 1 < words.len(),
        "alternatives" => word(at + 1) == "to",
        "best" => !matches!(word(at + 1), "" | "practice" | "practices" | "way" | "ways"),
        "top" => word(at + 1).parse::<u16>().is_ok_and(|count| count > 0),
        _ => false,
    });
    if compares {
        return Some(ResearchKind::Compare);
    }
    let tracks = (0..words.len()).any(|at| match word(at) {
        "keep" => word(at + 1) == "track" && word(at + 2) == "of",
        "what's" | "whats" => word(at + 1) == "new",
        _ => false,
    });
    tracks.then_some(ResearchKind::Track)
}

/// The effective blank-field values the research configuration sets (R-36).
///
/// # Arguments
///
/// * `research` - the `research` section of the loaded configuration.
///
/// # Returns
///
/// One entry per option whose default the configuration holds.
#[must_use]
pub fn create_defaults(
    research: &codemason_config::config::ResearchConfig,
) -> BTreeMap<&'static str, String> {
    let mut out = BTreeMap::new();
    out.insert("--max-concepts", research.max_concepts.to_string());
    out.insert("--max-findings", research.max_findings.to_string());
    out.insert("--max-queries", research.max_queries.to_string());
    out.insert(
        "--max-concurrent-research-units",
        research
            .supervisor
            .max_concurrent_research_units
            .to_string(),
    );
    // R-47: the tuning knobs set once in `research.limits`.
    let limits = &research.limits;
    let knobs = [
        (
            "--fetch-concurrency",
            limits.fetch_concurrency.map(|v| v.to_string()),
        ),
        (
            "--local-concurrently",
            limits.local_concurrency.map(|v| v.to_string()),
        ),
        (
            "--fetch-timeout-secs",
            limits.fetch_timeout_secs.map(|v| v.to_string()),
        ),
        (
            "--web-phase-timeout-secs",
            limits.web_phase_timeout_secs.map(|v| v.to_string()),
        ),
        (
            "--local-phase-timeout-secs",
            limits.local_phase_timeout_secs.map(|v| v.to_string()),
        ),
        (
            "--search-max-retries",
            limits.search_max_retries.map(|v| v.to_string()),
        ),
        (
            "--search-retry-base-delay-ms",
            limits.search_retry_base_delay_ms.map(|v| v.to_string()),
        ),
        (
            "--max-search-calls",
            limits.max_search_calls.map(|v| v.to_string()),
        ),
        (
            "--max-web-results",
            limits.max_web_results.map(|v| v.to_string()),
        ),
        (
            "--max-local-sources",
            limits.max_local_sources.map(|v| v.to_string()),
        ),
        (
            "--max-synthesis-sources",
            limits.max_synthesis_sources.map(|v| v.to_string()),
        ),
    ];
    for (flag, value) in knobs {
        if let Some(value) = value {
            out.insert(flag, value);
        }
    }
    // The answer Clarify's unset segment gives (PR 244 review).
    if let Some(clarify) = research.clarify {
        out.insert("--clarify", if clarify { "on" } else { "off" }.to_string());
    }
    let models = [
        (
            "--summarization-model",
            &research.models.summarization_model,
        ),
        ("--research-model", &research.models.research_model),
        ("--compression-model", &research.models.compression_model),
        ("--final-report-model", &research.models.final_report_model),
    ];
    for (flag, model) in models {
        if let Some(model) = model {
            out.insert(flag, model.clone());
        }
    }
    out
}

/// What the Research menu's Create dialog hands over: the two positionals and
/// one value per [`CREATE_OPTIONS`] entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchCreate {
    /// The item name (`create <name>`).
    pub name: String,
    /// The topic, which a run seeded only from URLs or files leaves empty.
    pub topic: String,
    /// The research type (`--type`).
    pub kind: ResearchKind,
    /// The options to compare (`--alternative`), which only a comparison sends.
    pub alternatives: Vec<String>,
    /// What to compare on or to record (`--property`), which a report does not
    /// send.
    pub properties: Vec<String>,
    /// One value per option, keyed by [`OptionSpec::flag`]. An absent or empty
    /// value is the option left out, so the configured default applies.
    values: BTreeMap<&'static str, String>,
}

impl ResearchCreate {
    /// The value held for `flag`, or `""` when it is not set.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    #[must_use]
    pub fn text(&self, flag: &str) -> &str {
        self.values.get(flag).map_or("", String::as_str)
    }

    /// The value of `flag` for editing, created empty when it is not set.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    pub fn text_mut(&mut self, flag: &'static str) -> &mut String {
        self.values.entry(flag).or_default()
    }

    /// Whether a [`Kind::Switch`] option is on.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    #[must_use]
    pub fn is_on(&self, flag: &str) -> bool {
        self.values.get(flag).is_some_and(|value| value == ON)
    }

    /// Switch a [`Kind::Switch`] option on or off.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    /// * `on` - whether it is set.
    pub fn set_on(&mut self, flag: &'static str, on: bool) {
        if on {
            self.values.insert(flag, ON.to_string());
        } else {
            self.values.remove(flag);
        }
    }

    /// A [`Kind::TriSwitch`] option's answer: `None` leaves it to the
    /// configuration.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag (its "on" flag).
    #[must_use]
    pub fn tri(&self, flag: &str) -> Option<bool> {
        match self.values.get(flag).map(String::as_str) {
            Some(ON) => Some(true),
            Some(OFF) => Some(false),
            _ => None,
        }
    }

    /// Set a [`Kind::TriSwitch`] option's answer.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag (its "on" flag).
    /// * `value` - `Some(true)` to force it on, `Some(false)` to force it off,
    ///   `None` to leave it to the configuration.
    pub fn set_tri(&mut self, flag: &'static str, value: Option<bool>) {
        match value {
            Some(true) => self.values.insert(flag, ON.to_string()),
            Some(false) => self.values.insert(flag, OFF.to_string()),
            None => self.values.remove(flag),
        };
    }

    /// The first option whose value cannot be used, as the message a typed
    /// command's refusal carries, or `None` when every value is usable.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        self.problem_at().map(|(_, problem)| problem)
    }

    /// [`Self::problem`] with the option it is about, so a dialog can take the
    /// reader to the field (R-37).
    #[must_use]
    pub fn problem_at(&self) -> Option<(&'static OptionSpec, String)> {
        CREATE_OPTIONS.iter().find_map(|spec| {
            spec.error(self.text(spec.flag))
                .map(|problem| (spec, problem))
        })
    }

    /// The alternatives the command carries: none unless a comparison is made,
    /// whatever the form still holds.
    fn sent_alternatives(&self) -> &[String] {
        match self.kind {
            ResearchKind::Compare => &self.alternatives,
            ResearchKind::Report | ResearchKind::Track => &[],
        }
    }

    /// The properties the command carries: a report takes none.
    fn sent_properties(&self) -> &[String] {
        match self.kind {
            ResearchKind::Compare | ResearchKind::Track => &self.properties,
            ResearchKind::Report => &[],
        }
    }

    /// Whether the command carries `--use-local`: only a report searches the
    /// project's files.
    fn sends_project_files(&self) -> bool {
        self.kind == ResearchKind::Report && self.is_on("--use-local")
    }

    /// Why the alternatives cannot all be compared, or `None` when they can.
    ///
    /// The run would leave out the ones past its limit, so a form says so
    /// before the start. Alternatives that are not sent are never a problem.
    #[must_use]
    pub fn alternatives_problem(&self) -> Option<String> {
        let over = excess(self.sent_alternatives(), MAX_ALTERNATIVES)?;
        Some(format!(
            "A comparison holds up to {MAX_ALTERNATIVES} alternatives. Remove {over}."
        ))
    }

    /// Why the details cannot all be recorded, or `None` when they can.
    ///
    /// Only a tracker has a limit: a comparison keeps every property it is
    /// given.
    #[must_use]
    pub fn properties_problem(&self) -> Option<String> {
        if self.kind != ResearchKind::Track {
            return None;
        }
        let over = excess(&self.properties, MAX_DETAILS)?;
        Some(format!(
            "A tracker records up to {MAX_DETAILS} details. Remove {over}."
        ))
    }

    /// How a group's options stand (R-37): whether any holds a value the
    /// command would refuse, and how many hold a value at all (a blank option
    /// is its default, so a value is a change from it).
    ///
    /// # Arguments
    ///
    /// * `group` - the group's heading, one of [`GROUPS`].
    /// * `skip` - flags not counted (the ones a dialog shows elsewhere).
    ///
    /// # Returns
    ///
    /// `(has_error, changed)`.
    #[must_use]
    pub fn group_status(&self, group: &str, skip: &[&str]) -> (bool, usize) {
        CREATE_OPTIONS
            .iter()
            .filter(|spec| spec.group == group && !skip.contains(&spec.flag))
            .fold((false, 0), |(error, changed), spec| {
                let value = self.text(spec.flag);
                (
                    error || spec.error(value).is_some(),
                    changed + usize::from(!value.trim().is_empty()),
                )
            })
    }

    /// The `/research create` command these values name.
    ///
    /// # Errors
    ///
    /// Returns the first unusable option's message, worded as the parser words
    /// it (`invalid value for \`--iterations 3x\`: expected an integer`), so a
    /// dialog and a typed command refuse a value in the same words.
    pub fn to_command(&self) -> Result<ResearchCliCommand, String> {
        if let Some(problem) = self.problem() {
            return Err(problem);
        }
        let flag = |name: &'static str| self.text(name).trim().to_string();
        Ok(ResearchCliCommand::Create {
            name: self.name.trim().to_string(),
            topic: self.topic.trim().to_string(),
            from_urls: self.lines("--from-url"),
            from_files: self.lines("--from-file"),
            iterations: self.number("--iterations")?,
            depth: optional(&flag("--depth")),
            tier: optional(&flag("--tier")),
            chapter_count: self.number("--chapter-count")?,
            mode: optional(&flag("--mode")),
            summarization_model: optional(&flag("--summarization-model")),
            research_model: optional(&flag("--research-model")),
            compression_model: optional(&flag("--compression-model")),
            final_report_model: optional(&flag("--final-report-model")),
            max_concurrent_research_units: self.number("--max-concurrent-research-units")?,
            clarify: self.tri("--clarify"),
            format: optional(&flag("--format")),
            sources_dir: optional(&flag("--sources-dir")),
            template: optional(&flag("--template")),
            fetch_concurrency: self.number("--fetch-concurrency")?,
            local_concurrency: self.number("--local-concurrently")?,
            use_local: self.sends_project_files(),
            use_specs: self.is_on("--use-specs"),
            use_low_relevance: self.is_on("--use-low-relevance"),
            papers: self.is_on("--papers"),
            // PDFs are always read.
            use_pdf: false,
            oa_recovery: self.tri("--oa-enable"),
            fetch_timeout_secs: self.number("--fetch-timeout-secs")?,
            web_phase_timeout_secs: self.number("--web-phase-timeout-secs")?,
            local_phase_timeout_secs: self.number("--local-phase-timeout-secs")?,
            search_max_retries: self.number("--search-max-retries")?,
            search_retry_base_delay_ms: self.number("--search-retry-base-delay-ms")?,
            max_web_results: self.number("--max-web-results")?,
            max_search_calls: self.number("--max-search-calls")?,
            max_queries: self.number("--max-queries")?,
            max_local_sources: self.number("--max-local-sources")?,
            max_synthesis_sources: self.number("--max-synthesis-sources")?,
            max_concepts: self.number("--max-concepts")?,
            max_findings: self.number("--max-findings")?,
            brief: optional(&flag("--brief")),
            evaluate: self.is_on("--evaluate"),
            review_plan: self.is_on("--review-plan"),
            collection: Some(self.text("--collection").to_string()).filter(|c| !c.is_empty()),
            tags: self.lines("--tag"),
            url_cloak: self.is_on("--url-cloak"),
            max_age: self.age()?,
            domain_filter: codemason_research::DomainFilter::new(
                self.lines("--site"),
                self.lines("--exclude-site"),
                self.is_on("--prefer-sites"),
            ),
            research_type: self.type_value().map(str::to_string),
            alternatives: self.sent_alternatives().to_vec(),
            properties: self.sent_properties().to_vec(),
            no_review: false,
        })
    }

    /// The `/research create` command line these values name.
    ///
    /// The run records this line in its frontmatter, and `/research update`
    /// replays it, so it carries every option that was given and no other, and
    /// it reads back as exactly the values that were written: see `quote` for
    /// how a value is written so the replay parser returns it unchanged.
    ///
    /// # Returns
    ///
    /// The command text, without its leading `/`.
    #[must_use]
    pub fn invocation(&self) -> String {
        let mut out = format!("/research create {}", self.name.trim());
        let topic = self.topic.trim();
        if !topic.is_empty() {
            push_value(&mut out, &quote(topic));
        }
        if let Some(kind) = self.type_value() {
            push_value(&mut out, "--type");
            push_value(&mut out, kind);
        }
        for spec in CREATE_OPTIONS {
            match spec.kind {
                Kind::Switch => {
                    let hidden = spec.flag == "--use-local" && !self.sends_project_files();
                    if self.is_on(spec.flag) && !hidden {
                        out.push(' ');
                        out.push_str(spec.flag);
                    }
                }
                Kind::TriSwitch { on, off } => match self.tri(spec.flag) {
                    Some(true) => push_value(&mut out, on),
                    Some(false) => push_value(&mut out, off),
                    None => {}
                },
                Kind::Lines => {
                    for value in self.lines(spec.flag) {
                        push_value(&mut out, spec.flag);
                        push_value(&mut out, &quote(&value));
                    }
                }
                Kind::Text | Kind::Integer(_) | Kind::Choice(_) | Kind::Age => {
                    let value = self.text(spec.flag).trim();
                    if !value.is_empty() {
                        push_value(&mut out, spec.flag);
                        push_value(&mut out, &quote(value));
                    }
                }
            }
        }
        for (flag, values) in [
            ("--alternative", self.sent_alternatives()),
            ("--property", self.sent_properties()),
        ] {
            for value in values {
                push_value(&mut out, flag);
                push_value(&mut out, &quote(value));
            }
        }
        out
    }

    /// The `--type` value, or `None` for a report, which is what a command
    /// without the flag makes.
    fn type_value(&self) -> Option<&'static str> {
        match self.kind {
            ResearchKind::Report => None,
            ResearchKind::Compare | ResearchKind::Track => Some(self.kind.as_str()),
        }
    }

    /// The values of a [`Kind::Lines`] option: one per line, or several in one
    /// field separated by commas, trimmed, blank ones dropped.
    ///
    /// A dialog shows one field per flag, so the repeatable flags take their
    /// second value beside the first; the parser itself repeats the flag, and
    /// [`Self::invocation`] writes it that way.
    ///
    /// `\,` is a comma that belongs to the value and `\\` a literal backslash,
    /// so a source URL such as `https://example.com/search?q=rust,async` or a
    /// path named `notes,2026.md` stays one value instead of becoming two.
    /// Any other backslash is itself, which keeps a Windows path such as
    /// `C:\notes\a.md` as it was typed.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    pub fn lines(&self, flag: &str) -> Vec<String> {
        let mut values = Vec::new();
        let mut current = String::new();
        let mut chars = self.text(flag).chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some(',') => current.push(','),
                    Some('\\') => current.push('\\'),
                    Some(other) => {
                        current.push('\\');
                        current.push(other);
                    }
                    None => current.push('\\'),
                },
                '\n' | ',' => {
                    let value = current.trim();
                    if !value.is_empty() {
                        values.push(value.to_string());
                    }
                    current.clear();
                }
                other => current.push(other),
            }
        }
        let value = current.trim();
        if !value.is_empty() {
            values.push(value.to_string());
        }
        values
    }

    /// Set a [`Kind::Lines`] option to `values`, written so [`Self::lines`]
    /// reads them back: comma-separated, with a comma or backslash inside a
    /// value escaped. The dialog's chip fields edit an option this way.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    /// * `values` - the values, in order.
    pub fn set_lines(&mut self, flag: &'static str, values: &[String]) {
        let text = values
            .iter()
            .map(|v| v.replace('\\', "\\\\").replace(',', "\\,"))
            .collect::<Vec<_>>()
            .join(", ");
        *self.text_mut(flag) = text;
    }

    /// A [`Kind::Integer`] value, or `None` when it was left blank.
    ///
    /// The type is the flag's own field type, so a value
    /// [`OptionSpec::error`] accepted is one the command can hold.
    ///
    /// # Errors
    ///
    /// Returns the parser's own message for a value that is not an integer of
    /// that width.
    fn number<T: std::str::FromStr>(&self, flag: &str) -> Result<Option<T>, String> {
        let raw = self.text(flag).trim();
        if raw.is_empty() {
            return Ok(None);
        }
        raw.parse::<T>()
            .map(Some)
            .map_err(|_| format!("invalid value for `{flag} {raw}`: expected an integer"))
    }

    /// `--age` as the span it names.
    ///
    /// # Errors
    ///
    /// Returns the span parser's own message for a value that names no span.
    fn age(&self) -> Result<Option<AgeSpan>, String> {
        let raw = self.text("--age").trim();
        if raw.is_empty() {
            return Ok(None);
        }
        AgeSpan::parse(raw)
            .map(Some)
            .map_err(|error| format!("invalid value for `--age {raw}`: {error}"))
    }
}

/// How many of `names` are past `limit`, counted as a run counts them, or
/// `None` when they fit.
fn excess(names: &[String], limit: usize) -> Option<usize> {
    let count = distinct_names(names).len();
    count.checked_sub(limit).filter(|over| *over > 0)
}

/// How a switch's "on" answer is stored, so one map holds every option.
const ON: &str = "1";

/// How a [`Kind::TriSwitch`] option's "off" answer is stored.
const OFF: &str = "0";

/// `text` as a value, or `None` when it is blank.
///
/// # Arguments
///
/// * `text` - the field's contents.
#[must_use]
fn optional(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

/// Append `value` to `out`, preceded by a space.
fn push_value(out: &mut String, value: &str) {
    out.push(' ');
    out.push_str(value);
}

/// `value` as the replay parser reads it back, unchanged.
///
/// A recorded line is re-read by `ResearchCliCommand::parse_recorded`, whose
/// tokenizer groups a quoted run of characters into one token, drops the quotes
/// themselves, and understands `\"` and `\\` for the two characters a quoted
/// value may also hold. A value is therefore quoted, and those two characters
/// escaped, as soon as it holds whitespace, a quote, a backslash, or a leading
/// `-`, the character that would otherwise make it a flag. Recorded parsing
/// reads a quoted token as a literal, so a topic of `--use-local` comes back as
/// that topic instead of setting the switch, and a topic of `Why "Rust" now`
/// keeps its quotes.
///
/// # Arguments
///
/// * `value` - the value to write.
fn quote(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.starts_with('-')
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\\');
    if plain {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// One row of the Research menu's List dialog: an item under the focused
/// session's `research/` root, as `/research list` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchRow {
    /// The item's name - its directory under the research root, and the value
    /// `/research update <name>` and `/research open <name>` take.
    pub name: String,
    /// The title from the report's frontmatter.
    pub title: String,
    /// The free-form topic the run was created for.
    pub topic: String,
    /// The lifecycle status (`draft`, `in-progress`, `complete`,
    /// `archived`), or [`STATUS_RUNNING`] for a run going now and
    /// [`STATUS_UNREADABLE`] for a folder whose report cannot be read.
    pub status: String,
    /// The creation instant, RFC 3339.
    pub created_at: String,
    /// The last-write instant, RFC 3339.
    pub modified_at: String,
    /// The command the item's frontmatter recorded, which `/research update`
    /// replays: the List's Update confirmation shows it (R-33).
    pub invocation: Option<String>,
    /// The newest `DECK-*.md` in the item's folder, which the row's View deck
    /// opens (R-32).
    pub deck: Option<std::path::PathBuf>,
    /// The collection the item belongs to (gap G6).
    pub collection: Option<String>,
    /// The item's tags (gap G6).
    pub tags: Vec<String>,
}

/// What the List dialog's row menu asks of an item (R-32).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResearchManage {
    /// Archive it, as `/research archive` does.
    Archive,
    /// Return it from the archive, as `/research unarchive` does.
    Unarchive,
    /// Delete it, as `/research delete --yes` does.
    Delete,
}

/// The status of a List row for a run going now (R-34).
pub const STATUS_RUNNING: &str = "running";

/// The status of a List row whose folder has no report that can be read
/// (R-34).
pub const STATUS_UNREADABLE: &str = "unreadable";

impl ResearchRow {
    /// The `YYYY-MM-DD` day the item was last written, as the dialog's
    /// `Updated` column shows it.
    ///
    /// A frontmatter date that does not start with a date is shown whole
    /// rather than cut short.
    #[must_use]
    pub fn updated(&self) -> &str {
        self.modified_at.get(..10).unwrap_or(&self.modified_at)
    }
}

/// Every research item under `research_root`, newest first.
///
/// Archived items are included, with the `archived` status, so the List's
/// Show archived chip can offer them (R-32). A folder that holds no report, or
/// a report whose frontmatter does not parse, is listed as
/// [`STATUS_UNREADABLE`] rather than skipped (R-34): a run that failed early
/// leaves such a folder, and a list that hid it would contradict its card.
///
/// This is what the Research menu's List dialog draws: a dialog cannot await,
/// so the same items `/research list` lists are read here synchronously, from
/// each item's report frontmatter. The root is read on every call, so a dialog
/// opened after an item was added, updated or removed elsewhere shows what is
/// on disk now.
///
/// # Arguments
///
/// * `research_root` - the focused session's `research/` directory.
///
/// # Returns
///
/// The rows, newest first; an empty list when the directory does not exist or
/// cannot be read, so the dialog says there is nothing rather than failing.
#[must_use]
pub fn research_index(research_root: &std::path::Path) -> Vec<ResearchRow> {
    let Ok(entries) = std::fs::read_dir(research_root) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(dir_name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        // `_templates` and anything dotted is not an item.
        if dir_name.starts_with('_') || dir_name.starts_with('.') {
            continue;
        }
        let Ok(name) = ResearchName::try_new(dir_name) else {
            continue;
        };
        // One unreadable item (no report yet, a hand edit that will not parse,
        // permissions) is listed as such, never hides the others.
        let item = report_path(&dir)
            .ok_or("no report")
            .and_then(|report| read_frontmatter_block(&report).ok_or("report cannot be read"))
            .and_then(|text| {
                let (frontmatter, _) = ResearchIo::split_frontmatter(&text);
                ResearchItem::from_frontmatter(&frontmatter)
                    .map_err(|_| "frontmatter does not parse")
            });
        let deck = newest_deck(&dir);
        let row = match item {
            Ok(item) => ResearchRow {
                name: name.to_string(),
                title: item.title,
                topic: item.topic,
                status: item.status.as_str().to_string(),
                created_at: item.created_at.to_rfc3339(),
                modified_at: item.modified_at.to_rfc3339(),
                invocation: item.invocation,
                deck,
                collection: item.collection,
                tags: item.tags,
            },
            Err(reason) => ResearchRow {
                name: name.to_string(),
                title: name.to_string(),
                topic: reason.to_string(),
                status: STATUS_UNREADABLE.to_string(),
                created_at: String::new(),
                modified_at: String::new(),
                invocation: None,
                deck,
                collection: None,
                tags: Vec::new(),
            },
        };
        rows.push(row);
    }
    // Newest first, as `/research list` sorts. Every timestamp is rendered by
    // the same RFC 3339 writer, so comparing them as text is comparing them in
    // time.
    rows.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
    rows
}

/// The newest `DECK-*.md` file in an item's folder, by name: deck names carry
/// their date (`DECK-YYYY-MM-DD.md`), so the greatest name is the newest.
/// What the research viewer shows about the open report (R-40).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchViewMeta {
    /// The item's status, as `/research list` names it.
    pub status: String,
    /// How many sources the item cites.
    pub sources: usize,
    /// When the item last changed, as `2026-12-11 14:03 UTC`.
    pub updated: String,
    /// The item's topic.
    pub topic: String,
    /// The command line that made the item, which Update runs again.
    pub invocation: Option<String>,
    /// The newest slide deck in the item's folder, if one was built.
    pub deck: Option<std::path::PathBuf>,
}

/// Read what the research viewer shows about the report at `report` (R-40):
/// its frontmatter's status, source count, update time, topic and command,
/// and the newest deck beside it.
///
/// Token use is not here: the engine totals it during a run (R-16) but does
/// not record it in the item.
///
/// # Arguments
///
/// * `report` - the item's `RESEARCH.md`.
///
/// # Returns
///
/// The metadata, or `None` when the report or its frontmatter cannot be read.
#[must_use]
pub fn research_view_meta(report: &std::path::Path) -> Option<ResearchViewMeta> {
    let text = read_frontmatter_block(report)?;
    let (frontmatter, _) = ResearchIo::split_frontmatter(&text);
    let item = ResearchItem::from_frontmatter(&frontmatter).ok()?;
    // The frontmatter records the sources as a count (`sources: 12`), which
    // `from_frontmatter` does not read back into `item.sources`.
    let sources = frontmatter
        .lines()
        .find_map(|line| line.trim().strip_prefix("sources:"))
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0);
    Some(ResearchViewMeta {
        status: item.status.as_str().to_string(),
        sources,
        updated: item.modified_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        topic: item.topic,
        invocation: item.invocation,
        deck: report.parent().and_then(newest_deck),
    })
}

fn newest_deck(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| {
            name.starts_with("DECK-")
                && std::path::Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .max()
        .map(|name| dir.join(name))
}

/// A column the List can be sorted by (R-35).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResearchSort {
    /// By item name.
    Name,
    /// By title.
    Title,
    /// By status word.
    Status,
    /// By the last-write instant (the default, newest first).
    #[default]
    Updated,
}

/// Keep the rows that match `query` and order them by `sort` (R-35).
///
/// The query matches, ignoring case, anywhere in a row's name, title, topic
/// or status; a blank query keeps every row. Rows that sort equal keep their
/// order, so a column's ties stay newest first.
///
/// # Arguments
///
/// * `rows` - the rows to filter and sort, in place.
/// * `query` - the search field's text.
/// * `sort` - the column to order by.
/// * `ascending` - `true` for A to Z (oldest first for Updated).
pub fn search_and_sort(
    rows: &mut Vec<ResearchRow>,
    query: &str,
    sort: ResearchSort,
    ascending: bool,
) {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        rows.retain(|row| {
            [&row.name, &row.title, &row.topic, &row.status]
                .iter()
                .any(|field| field.to_lowercase().contains(&query))
        });
    }
    rows.sort_by(|a, b| {
        let order = match sort {
            ResearchSort::Name => a.name.cmp(&b.name),
            ResearchSort::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            ResearchSort::Status => a.status.cmp(&b.status),
            ResearchSort::Updated => a.modified_at.cmp(&b.modified_at),
        };
        if ascending { order } else { order.reverse() }
    });
}

/// The List's rows with the runs going now merged in (R-34).
///
/// A run whose item is already listed has its row's status replaced by
/// [`STATUS_RUNNING`]; a run whose item has no report yet gets a row of its
/// own, first, titled with its topic. The scan reads the disk and the runs are
/// app-core's trackers, so the two are merged when the dialog draws rather than
/// when the scan lands: a run that starts or ends while the dialog is open shows
/// at once.
///
/// # Arguments
///
/// * `rows` - the scanned rows.
/// * `live` - each running run's item name and topic.
///
/// # Returns
///
/// The rows with the running ones marked or added.
#[must_use]
pub fn with_live_runs<'a>(
    rows: &[ResearchRow],
    live: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<ResearchRow> {
    let mut merged = rows.to_vec();
    let mut added = Vec::new();
    // A new run's row is stamped as written now, so newest-first puts it at
    // the top where a run that just started belongs.
    let now = chrono::Utc::now().to_rfc3339();
    for (name, topic) in live {
        match merged.iter_mut().find(|row| row.name == name) {
            Some(row) => row.status = STATUS_RUNNING.to_string(),
            None => added.push(ResearchRow {
                name: name.to_string(),
                title: topic.to_string(),
                topic: topic.to_string(),
                status: STATUS_RUNNING.to_string(),
                created_at: String::new(),
                modified_at: now.clone(),
                invocation: None,
                deck: None,
                collection: None,
                tags: Vec::new(),
            }),
        }
    }
    added.extend(merged);
    added
}

/// The most of a report [`read_frontmatter_block`] reads looking for the
/// frontmatter's end.
const FRONTMATTER_READ_LIMIT: u64 = 64 * 1024;

/// The opening lines of the report at `path`, through the line that closes
/// its frontmatter (R-29).
///
/// The List needs only the frontmatter, and a report can be megabytes: the
/// read stops at the closing `---`, or after [`FRONTMATTER_READ_LIMIT`] bytes.
/// The body is never decoded, so it need not even be valid UTF-8.
///
/// # Returns
///
/// The text read, or `None` when the file cannot be opened or its first
/// lines are not text.
pub(super) fn read_frontmatter_block(path: &std::path::Path) -> Option<String> {
    use std::io::{BufRead, Read};
    let file = std::fs::File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file.take(FRONTMATTER_READ_LIMIT));
    let mut text = String::new();
    let mut fences = 0;
    loop {
        let start = text.len();
        if reader.read_line(&mut text).ok()? == 0 {
            break;
        }
        let line = text[start..].trim();
        if line == "---" {
            fences += 1;
            if fences == 2 {
                break;
            }
        } else if fences == 0 && !line.is_empty() {
            // No frontmatter opens the report: nothing more to look for.
            // Blank lines and indentation before the opening fence are
            // allowed, as `ResearchIo::split_frontmatter` allows them.
            break;
        }
    }
    Some(text)
}

/// What a background read of a project's research items deposits for
/// [`App::poll_research_list`](crate::app::App::poll_research_list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchListScan {
    /// The `research/` root the rows were read from.
    ///
    /// A scan that lands after the reader moved to another session describes
    /// that session's project, not this one's, so the pass compares it with the
    /// root in front of the reader now.
    pub root: std::path::PathBuf,
    /// The rows, newest first, as [`research_index`] returned them.
    pub rows: Vec<ResearchRow>,
}

/// The report file in an item directory: its newest dated report, or the
/// legacy undated `RESEARCH.md`.
///
/// # Arguments
///
/// * `dir` - the item's directory.
pub(super) fn report_path(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .collect();
    pick_research_file_name(&names).map(|name| dir.join(name))
}
