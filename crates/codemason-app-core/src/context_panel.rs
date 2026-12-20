//! Frontend-neutral view model of the Context panel (spec `contextpanel`).
//!
//! [`context_view`] turns a [`ContextPartitionSnapshot`] into what the panel
//! shows: how much of the model's context window is used (FR-010/FR-012),
//! the tokens sent on the last turn, one [`ContextRow`] per partition with
//! its share of the window and the items inside it (FR-005..FR-009), the
//! history message count (FR-008), the free headroom (FR-012) and the
//! stream I/O byte counts. Ratios are `None` when the model advertises no
//! window (FR-011).
//!
//! The rows do not overlap, so they stack into one usage bar: the system
//! prompt row is the prompt without its skills, memory and instruction-file
//! parts, which have rows of their own, and the tool catalog is split into
//! built-in and MCP tools. Where the provider has reported a count the rows are
//! apportioned to it, so they sum to
//! [`ContextPartitionSnapshot::used_tokens`] - which is the reported count, not
//! the estimate - and the bar ends exactly where the header says usage ends.
//!
//! [`ContextView::text_lines`] is the panel's plain text, the copy source of
//! its text selection.
//!
//! The view is a UI-only artifact: building it reads the snapshot and never
//! touches the conversation (FR-016).
//!
//! Dependencies: [`crate::app::ContextPartitionSnapshot`] for the values.

use crate::app::{ContextItem, ContextPartitionSnapshot};

/// Compact a token estimate into a short form (`123`, `12.3k`, `1.2M`).
///
/// # Arguments
///
/// * `tokens` - the estimate to format.
///
/// # Returns
///
/// The count, with a `k` or `M` suffix from a thousand up.
#[must_use]
pub fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// The whole percent of `window` that `tokens` fills, rounded half away from
/// zero and capped at 100.
///
/// Every surface that shows context usage as a whole percentage goes through
/// this: the status bar's `Context: N%`, the dock tab's `Context (N%)` and the
/// panel header. Two surfaces that agree on the token counts would still show
/// different numbers if one truncated and the other rounded, so the rounding
/// lives here instead of in each of them.
///
/// # Arguments
///
/// * `tokens` - the tokens in use.
/// * `window` - the model's context window, or `None` when it is unknown.
///
/// # Returns
///
/// The percentage, or `None` when the window is unknown or empty or nothing
/// has been sent yet.
#[must_use]
pub fn whole_percent(tokens: u64, window: Option<u64>) -> Option<u64> {
    let window = window?;
    if window == 0 || tokens == 0 {
        return None;
    }
    // Half away from zero in integers: `round(tokens * 100 / window)` is
    // `(tokens * 200 + window) / (2 * window)` for non-negative values. The
    // `f64` form was wrong at the boundary - 28,500 of 100,000 came out as
    // 28.499999999999996 and rounded down to 28 - and lost precision once the
    // product left the mantissa. `u128` holds the product exactly and cannot
    // overflow, so the result is the exact quotient.
    let numerator = u128::from(tokens) * 200 + u128::from(window);
    let whole = numerator / (u128::from(window) * 2);
    Some(u64::try_from(whole.min(100)).unwrap_or(100))
}

/// Format a share of the window as `12.3%`, or `unknown` without a window.
///
/// # Arguments
///
/// * `percent` - the share, from [`ContextPartitionSnapshot::percent_of_window`].
///
/// # Returns
///
/// The percentage with one decimal, or `unknown`.
#[must_use]
pub fn format_percent(percent: Option<f64>) -> String {
    percent.map_or_else(|| "unknown".to_string(), |pct| format!("{pct:.1}%"))
}

/// Which partition a [`ContextRow`] shows; a frontend keys its colours by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextCategory {
    /// The system prompt, without the parts that have rows of their own.
    SystemPrompt,
    /// The skills listed in the system prompt.
    Skills,
    /// The memory entries injected into the system prompt.
    Memory,
    /// The instruction file (AGENTS.md, ...) in the system prompt.
    Instructions,
    /// The built-in tool definitions.
    BuiltInTools,
    /// The MCP tool definitions.
    McpTools,
    /// The provider's per-tool wire envelope.
    ToolMetadata,
    /// The conversation history.
    History,
    /// What the provider counted beyond the partitions the panel can
    /// attribute: wire envelopes, tokenizer differences, and anything else the
    /// estimate does not model. Derived from the reported count, so it is not
    /// a partition and is absent from [`Self::ALL`].
    Unattributed,
}

impl ContextCategory {
    /// Every partition, in the order the panel lists the rows.
    ///
    /// [`Self::Unattributed`] is not here: it is a remainder rather than a
    /// partition, and [`context_view`] appends it after these rows only when
    /// the provider counted more than they sum to.
    pub const ALL: [Self; 8] = [
        Self::History,
        Self::SystemPrompt,
        Self::Skills,
        Self::Memory,
        Self::Instructions,
        Self::BuiltInTools,
        Self::McpTools,
        Self::ToolMetadata,
    ];

    /// The row's label.
    ///
    /// # Returns
    ///
    /// A short title-case name, e.g. `"MCP tools"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SystemPrompt => "System prompt",
            Self::Skills => "Skills",
            Self::Memory => "Memory",
            Self::Instructions => "Instruction files",
            Self::BuiltInTools => "Built-in tools",
            Self::McpTools => "MCP tools",
            Self::ToolMetadata => "Tool metadata",
            Self::History => "History",
            Self::Unattributed => "Unattributed",
        }
    }
}

/// One partition of the Context panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextRow {
    /// Which partition the row shows.
    pub category: ContextCategory,
    /// Token estimate of the partition.
    pub tokens: u64,
    /// Share of the context window, or `None` when the window is unknown.
    pub percent: Option<f64>,
    /// The items inside the partition, largest first; empty when the
    /// partition has no item breakdown.
    pub items: Vec<ContextItem>,
}

impl ContextRow {
    /// The row's label as the panel shows it.
    ///
    /// The two tool partitions carry how many of their tools the next request
    /// actually sends against how many the list holds, e.g. `Built-in tools (12
    /// sent of 140)` and `MCP tools (3 sent of 3)`; in lazy mode the unsent ones
    /// are the deferred tools `load_tools` can add. Every other partition shows
    /// its bare [`ContextCategory::label`].
    ///
    /// # Returns
    ///
    /// The title-case label, with the sent-of-total count in parentheses for the
    /// tool rows.
    #[must_use]
    pub fn label(&self) -> String {
        match self.category {
            ContextCategory::BuiltInTools | ContextCategory::McpTools => {
                let sent = self
                    .items
                    .iter()
                    .filter(|item| item.sent != Some(false))
                    .count();
                format!(
                    "{} ({} sent of {})",
                    self.category.label(),
                    sent,
                    self.items.len()
                )
            }
            _ => self.category.label().to_string(),
        }
    }
}

/// Render a row's items as indented text lines, with a group heading above
/// each contiguous run of items that share a group (the tool rows).
///
/// # Arguments
///
/// * `items` - the row's items, already ordered.
///
/// # Returns
///
/// One string per heading and item line.
fn context_item_lines(items: &[ContextItem]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut index = 0;
    while index < items.len() {
        let item = &items[index];
        if let Some(group) = item.group.as_deref() {
            let count = items[index..]
                .iter()
                .take_while(|other| other.group.as_deref() == Some(group))
                .count();
            let noun = if count == 1 { "tool" } else { "tools" };
            lines.push(format!("  {group} - {count} {noun}"));
            for entry in &items[index..index + count] {
                lines.push(context_item_line(entry));
            }
            index += count;
        } else {
            lines.push(context_item_line(item));
            index += 1;
        }
    }
    lines
}

/// One item's text line, with its sent/deferred marker when it is a tool item.
fn context_item_line(item: &ContextItem) -> String {
    let tokens = format_tokens(item.tokens);
    match item.sent {
        Some(true) => format!("  {}  {}  sent", item.name, tokens),
        Some(false) => format!("  {}  {}  deferred", item.name, tokens),
        None => format!("  {}  {}", item.name, tokens),
    }
}

/// What the Context panel shows, built by [`context_view`].
#[derive(Clone, Debug, PartialEq)]
pub struct ContextView {
    /// Tokens the last request used: the provider-reported count once there is
    /// one, else the sum of the rows' partitions (see
    /// [`ContextPartitionSnapshot::used_tokens`]).
    pub used_tokens: u64,
    /// The model's context window, or `None` when unknown.
    pub window_tokens: Option<u64>,
    /// Share of the window used, or `None` when the window is unknown. It is
    /// the share of [`Self::used_tokens`](Self::used_tokens), so it is the
    /// provider-reported share once there is one (FR-019).
    pub used_percent: Option<f64>,
    /// Tokens left in the window, or `None` when the window is unknown.
    pub free_tokens: Option<u64>,
    /// Share of the window left, or `None` when the window is unknown.
    pub free_percent: Option<f64>,
    /// Provider-reported input tokens of the last turn (zero before it).
    pub sent_tokens: u64,
    /// Messages in the conversation history.
    pub message_count: usize,
    /// The partitions in [`ContextCategory::ALL`] order, then
    /// [`ContextCategory::Unattributed`] when the provider counted more than
    /// they sum to. The rows are apportioned to
    /// [`Self::used_tokens`](Self::used_tokens), so whichever way the estimate
    /// errs against the reported count the rows add up to it and the usage bar
    /// cannot claim more of the window than the header does.
    pub rows: Vec<ContextRow>,
    /// Bytes streamed to the model this session.
    pub stream_out_bytes: u64,
    /// Bytes streamed from the model this session.
    pub stream_in_bytes: u64,
    /// Tool definitions the next request advertises (spec `metatoolspec`
    /// FR-018).
    pub tool_advertised_count: usize,
    /// Tool definitions deferred behind `load_tools` (0 with lazy mode off).
    pub tool_deferred_count: usize,
    /// Tools loaded into the session's adopted set.
    pub tool_loaded_count: usize,
    /// Estimated tokens of the deferred definitions; not part of the used
    /// total because the request does not send them.
    pub tool_deferred_tokens: u64,
}

impl ContextView {
    /// The panel's text, one string per line, as the copy source of its
    /// text selection.
    ///
    /// # Returns
    ///
    /// The header, the sent tokens, each row followed by its items
    /// (indented), the message count, the free space and the stream
    /// counters.
    #[must_use]
    pub fn text_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Context window  {}", self.usage_text()),
            format!("Sent to model  {}", format_tokens(self.sent_tokens)),
        ];
        for row in &self.rows {
            lines.push(format!(
                "{}  {}  {}",
                row.label(),
                format_tokens(row.tokens),
                format_percent(row.percent)
            ));
            lines.extend(context_item_lines(&row.items));
            if row.category == ContextCategory::History {
                lines.push(format!("  {}", self.messages_text()));
            }
        }
        lines.push(format!(
            "Free space  {}  {}",
            self.free_tokens
                .map_or_else(|| "unknown".to_string(), format_tokens),
            format_percent(self.free_percent)
        ));
        if self.tool_deferred_count > 0 {
            lines.push(format!(
                "Deferred tools  {}  {}  ({} loaded, {} advertised)",
                self.tool_deferred_count,
                format_tokens(self.tool_deferred_tokens),
                self.tool_loaded_count,
                self.tool_advertised_count,
            ));
        }
        lines.push(format!("Streamed  {}", self.streamed_text()));
        lines
    }

    /// The share of a known window the last request used, in whole percent.
    ///
    /// [`whole_percent`] answers `None` before the first request, which is what
    /// the dock tab wants (it shows the bare pane name rather than `(0%)`).
    /// The panel's header states a capacity instead, so a known window that
    /// nothing has been spent from is `0`, not `None`: it reads
    /// `0% used  0 / 100.0k` rather than claiming the window is unknown.
    ///
    /// # Returns
    ///
    /// The whole percentage, or `None` when the model's window is unknown.
    #[must_use]
    pub fn used_whole_percent(&self) -> Option<u64> {
        self.window_tokens
            .map(|window| whole_percent(self.used_tokens, Some(window)).unwrap_or(0))
    }

    /// The usage summary, e.g. `31% used  311.5k / 1.0M`, or
    /// `311.5k used  window unknown`.
    ///
    /// # Returns
    ///
    /// The header's text.
    #[must_use]
    pub fn usage_text(&self) -> String {
        match self.window_tokens {
            Some(window) => format!(
                "{}% used  {} / {}",
                self.used_whole_percent().unwrap_or(0),
                format_tokens(self.used_tokens),
                format_tokens(window)
            ),
            None => format!("{} used  window unknown", format_tokens(self.used_tokens)),
        }
    }

    /// The history message count, e.g. `3 messages`.
    ///
    /// # Returns
    ///
    /// The count with its unit.
    #[must_use]
    pub fn messages_text(&self) -> String {
        format!("{} messages", self.message_count)
    }

    /// The stream counters, e.g. `1.0 KB up  2.0 KB down`.
    ///
    /// # Returns
    ///
    /// The bytes streamed each way, in kilobytes.
    #[must_use]
    pub fn streamed_text(&self) -> String {
        let kb = |bytes: u64| format!("{:.1} KB", bytes as f64 / 1024.0);
        format!(
            "{} up  {} down",
            kb(self.stream_out_bytes),
            kb(self.stream_in_bytes)
        )
    }
}

/// Apportion `used` across `rows` in proportion to their estimates, which sum
/// to `estimate >= used`.
///
/// Each row keeps its share of the estimate. Integer division rounds every row
/// down, so the largest row takes the few tokens the rounding leaves over and
/// the result sums to `used` exactly, which is what keeps the stacked bar
/// ending where the header says the usage ends.
///
/// # Arguments
///
/// * `rows` - the partition rows, whose `tokens` sum to `estimate`.
/// * `estimate` - the total the rows were estimated at.
/// * `used` - the reported total to apportion.
///
/// # Returns
///
/// One token count per row, summing to `used`; the rows unchanged when
/// `estimate` is zero or `used` is not smaller than it.
fn apportion(rows: &[ContextRow], estimate: u64, used: u64) -> Vec<u64> {
    let parts: Vec<u64> = rows.iter().map(|row| row.tokens).collect();
    if estimate == 0 || used == 0 || used >= estimate {
        return parts;
    }
    let mut scaled: Vec<u64> = parts
        .iter()
        .map(|&part| {
            let share = u128::from(part) * u128::from(used) / u128::from(estimate);
            u64::try_from(share).unwrap_or(part)
        })
        .collect();
    let assigned: u64 = scaled.iter().sum();
    let remainder = used.saturating_sub(assigned);
    if remainder > 0
        && let Some((largest, _)) = scaled.iter().enumerate().max_by_key(|(_, tokens)| **tokens)
    {
        scaled[largest] = scaled[largest].saturating_add(remainder);
    }
    scaled
}

/// Build the Context panel's view model from `snapshot`.
///
/// # Arguments
///
/// * `snapshot` - the context partitions, normally
///   `App::context_effective_snapshot`.
/// * `stream_out_bytes` - bytes streamed to the model this session.
/// * `stream_in_bytes` - bytes streamed from the model this session.
///
/// # Returns
///
/// The view; its rows sum to `snapshot.used_tokens()`. A provider-report
/// surplus over the partitions appears as the [`ContextCategory::Unattributed`]
/// row, and a shortfall is apportioned across the partitions, so the rows match
/// the header's figure in both directions.
#[must_use]
pub fn context_view(
    snapshot: &ContextPartitionSnapshot,
    stream_out_bytes: u64,
    stream_in_bytes: u64,
) -> ContextView {
    let items = &snapshot.items;
    // FR-018: the tool rows' totals count the tools the request actually sends.
    // A deferred tool is listed (marked `deferred`) but is not part of the tool
    // catalog partition, so its estimate must not leak into the MCP row or be
    // subtracted from the Built-in row.
    let mcp_tokens: u64 = items
        .mcp_tools
        .iter()
        .filter(|item| item.sent != Some(false))
        .map(|item| item.tokens)
        .sum();
    let prompt_parts = snapshot.skills_tokens + snapshot.memory_tokens + snapshot.agents_md_tokens;
    let mut rows: Vec<ContextRow> = ContextCategory::ALL
        .into_iter()
        .map(|category| {
            let (tokens, items) = match category {
                ContextCategory::SystemPrompt => (
                    snapshot.system_prompt_tokens.saturating_sub(prompt_parts),
                    Vec::new(),
                ),
                ContextCategory::Skills => (snapshot.skills_tokens, items.skills.clone()),
                ContextCategory::Memory => (snapshot.memory_tokens, items.memories.clone()),
                ContextCategory::Instructions => {
                    (snapshot.agents_md_tokens, items.instruction_files.clone())
                }
                ContextCategory::BuiltInTools => (
                    snapshot.tool_catalog_tokens.saturating_sub(mcp_tokens),
                    items.built_in_tools.clone(),
                ),
                ContextCategory::McpTools => (mcp_tokens, items.mcp_tools.clone()),
                ContextCategory::ToolMetadata => (snapshot.tool_metadata_tokens, Vec::new()),
                ContextCategory::History => (snapshot.history_tokens, items.history.clone()),
                // Not a partition; appended below from the reported surplus.
                ContextCategory::Unattributed => (0, Vec::new()),
            };
            ContextRow {
                category,
                tokens,
                percent: snapshot.percent_of_window(tokens),
                items,
            }
        })
        .collect();
    let used_tokens = snapshot.used_tokens();
    let estimate = snapshot.total_tokens();
    // The provider counted less than the partitions estimate: the byte-based
    // estimate over-counts by a few percent. Scale the rows to the reported
    // total, so a row's printed share and its segment in the bar agree with the
    // header instead of drawing more of the window than the provider counted.
    if used_tokens < estimate {
        let apportioned = apportion(&rows, estimate, used_tokens);
        for (row, tokens) in rows.iter_mut().zip(apportioned) {
            row.tokens = tokens;
            row.percent = snapshot.percent_of_window(tokens);
        }
    }
    // The provider counted more than the partitions account for: the surplus
    // is context the estimate does not model, and it gets its own row so the
    // rows and the usage bar still add up to the reported total.
    let unattributed = used_tokens.saturating_sub(estimate);
    if unattributed > 0 {
        rows.push(ContextRow {
            category: ContextCategory::Unattributed,
            tokens: unattributed,
            percent: snapshot.percent_of_window(unattributed),
            items: Vec::new(),
        });
    }
    let free_tokens = snapshot.remaining_tokens();
    ContextView {
        used_tokens,
        window_tokens: snapshot.context_window_tokens.map(|w| w as u64),
        used_percent: snapshot.percent_of_window(used_tokens),
        free_tokens,
        free_percent: free_tokens.and_then(|free| snapshot.percent_of_window(free)),
        sent_tokens: snapshot.last_input_tokens,
        message_count: snapshot.history_message_count,
        rows,
        stream_out_bytes,
        stream_in_bytes,
        tool_advertised_count: snapshot.tool_advertised_count,
        tool_deferred_count: snapshot.tool_deferred_count,
        tool_loaded_count: snapshot.tool_loaded_count,
        tool_deferred_tokens: snapshot.tool_deferred_tokens,
    }
}
