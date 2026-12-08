//! The `Research` menu's backend: the `/research create` option list, and the
//! values a frontend's Create dialog hands over.
//!
//! The menu's two entries are `/research create` and `/research list`, but
//! neither travels as command text: the frontend asks for
//! [`CREATE_OPTIONS`] to draw a field per option and calls
//! [`App::research_create_from_menu`](crate::app::App::research_create_from_menu)
//! or [`App::research_list_from_menu`](crate::app::App::research_list_from_menu)
//! with the answer - the same backends the `/research` arms call, so the
//! report, the status line and the log entry are identical to a typed
//! command's.
//!
//! [`CREATE_OPTIONS`] is the one place the option list lives: it is what a
//! dialog draws (one field per entry, grouped by [`OptionSpec::group`]) and
//! what [`ResearchCreate::to_command`] reads, so a flag cannot be offered in
//! the dialog and then dropped on the way to the backend. An option's value is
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
//! name rule, and the `--age` span parser).

use std::collections::BTreeMap;

use codemason_research::cli::{ResearchCliCommand, parse_depth, parse_mode, parse_tier};
use codemason_research::run_config::{OutputFormat, ResearchMode};
use codemason_research::{AgeSpan, ResearchName};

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

    /// The value the run uses when this option is left out and nothing else
    /// changes it.
    ///
    /// It is the fallback `run_request` applies to an absent flag (`depth`
    /// standard, `tier` full, `mode` tiered, `format` report), so a dialog can
    /// name the value an unset option resolves to instead of leaving the
    /// reader to guess. `--format` is the one exception: another option
    /// changes what its absence means, so a frontend showing what an unset
    /// entry resolves to asks [`ResearchCreate::resolved_default`] instead.
    #[must_use]
    pub const fn default_value(self) -> &'static str {
        match self {
            Self::Depth => "standard",
            Self::Tier => "full",
            Self::Mode => "tiered",
            Self::Format => "report",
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
        hint: "shallow | standard | deep",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Depth),
    },
    OptionSpec {
        flag: "--tier",
        label: "Tier",
        hint: "light | full | dissertation",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Tier),
    },
    OptionSpec {
        flag: "--mode",
        label: "Mode",
        hint: "tiered | supervisor | competitive",
        group: GROUP_RUN,
        kind: Kind::Choice(Choice::Mode),
    },
    OptionSpec {
        flag: "--format",
        label: "Format",
        hint: "report | executive-summary | comparison-table | source-bibliography | imrad | \
               newsletter",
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
        flag: "--use-pdf",
        label: "Use PDFs",
        hint: "Enable PDF extraction",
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
        flag: "--fetch-concurrently",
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
        hint: "Ask one clarifying question before searching (off by default)",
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

/// What the Research menu's Create dialog hands over: the two positionals and
/// one value per [`CREATE_OPTIONS`] entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchCreate {
    /// The item name (`create <name>`).
    pub name: String,
    /// The topic, which a run seeded only from URLs or files leaves empty.
    pub topic: String,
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

    /// The value an unset `choice` resolves to, given the values held here.
    ///
    /// `--format` is the one option another changes. `run_request` implies
    /// `comparison-table` for an unset format when `--mode competitive` was
    /// chosen, and `report` otherwise, so naming the static fallback there
    /// would tell the reader a report is about to be written when a comparison
    /// table is. Every other option resolves to its
    /// [`Choice::default_value`]. The two rules must stay in step: this one is
    /// what the dialog says, that one is what the run does.
    ///
    /// # Arguments
    ///
    /// * `choice` - the enumerated option being left out.
    #[must_use]
    pub fn resolved_default(&self, choice: Choice) -> &'static str {
        let competitive = parse_mode(self.text("--mode")) == Some(ResearchMode::Competitive);
        match choice {
            Choice::Format if competitive => OutputFormat::ComparisonTable.as_str(),
            _ => choice.default_value(),
        }
    }

    /// The first option whose value cannot be used, as the message a typed
    /// command's refusal carries, or `None` when every value is usable.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        CREATE_OPTIONS
            .iter()
            .find_map(|spec| spec.error(self.text(spec.flag)))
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
            mode: optional(&flag("--mode")),
            summarization_model: optional(&flag("--summarization-model")),
            research_model: optional(&flag("--research-model")),
            compression_model: optional(&flag("--compression-model")),
            final_report_model: optional(&flag("--final-report-model")),
            max_concurrent_research_units: self.number("--max-concurrent-research-units")?,
            clarify: self.switch_answer("--clarify"),
            format: optional(&flag("--format")),
            sources_dir: optional(&flag("--sources-dir")),
            template: optional(&flag("--template")),
            fetch_concurrency: self.number("--fetch-concurrently")?,
            local_concurrency: self.number("--local-concurrently")?,
            use_local: self.is_on("--use-local"),
            use_specs: self.is_on("--use-specs"),
            use_low_relevance: self.is_on("--use-low-relevance"),
            papers: self.is_on("--papers"),
            use_pdf: self.is_on("--use-pdf"),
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
            url_cloak: self.is_on("--url-cloak"),
            max_age: self.age()?,
        })
    }

    /// The `/research create` command line these values name.
    ///
    /// The run records this line in its frontmatter, and `/research update`
    /// replays it, so it carries every option that was given and no other, and
    /// it reads back as exactly the values that were written: see [`quote`] for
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
        for spec in CREATE_OPTIONS {
            match spec.kind {
                Kind::Switch => {
                    if self.is_on(spec.flag) {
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
        out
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
    fn lines(&self, flag: &str) -> Vec<String> {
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

    /// A [`Kind::Switch`] option as the tri-state the command holds: on is
    /// `Some(true)`; off is `None`, because `--no-clarify` is a deprecated
    /// no-op and clarification is already off by default.
    ///
    /// # Arguments
    ///
    /// * `flag` - the option's flag.
    fn switch_answer(&self, flag: &str) -> Option<bool> {
        self.is_on(flag).then_some(true)
    }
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
