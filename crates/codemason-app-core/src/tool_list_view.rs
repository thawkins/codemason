//! The grouped, fixed-column `/tools list` table view (spec `metatoolspec`
//! FR-034, FR-035, FR-041).
//!
//! A `/tools list` report becomes one [`ToolTableView`]: its rows grouped into
//! bundle sections (the `core` bundle first, the permission families in
//! alphabetical order, then `mcp:*`, then `plugin:*`), each row carrying the
//! four columns the table shows - Tool, Status, Source and Summary - and a
//! status total kept in step with the rows. The GUI block and the plain-text
//! rendering both read this one view, built once per command from the report's
//! rows, so the summary line's counts and the table's rows cannot disagree
//! (FR-041).
//!
//! Depends on [`crate::message_blocks`] (the parsed report rows and their
//! [`ToolModelStatus`]), [`crate::styled::ThemeColor`] (the status colours) and
//! the agent crate's FR-038 description summary.

use std::collections::BTreeMap;

use crate::message_blocks::{ToolListRow, ToolModelStatus};
use crate::styled::ThemeColor;

/// The bundle name of the always-sent core tools (`core`).
const CORE_BUNDLE: &str = "core";
/// The prefix of an MCP server's bundle (`mcp:<server-id>`).
const MCP_PREFIX: &str = "mcp:";
/// The prefix of a plugin's bundle (`plugin:<plugin-id>`).
const PLUGIN_PREFIX: &str = "plugin:";
/// The fallback section for a row whose bundle and source name neither a
/// family, an MCP server nor a plugin.
const OTHER_BUNDLE: &str = "other";

/// Widest the Tool column is drawn in plain text, in characters.
pub const TOOL_COLUMN_CAP: usize = 32;
/// Widest the Status column is drawn, in characters: `not sent`, the longest
/// status word.
pub const STATUS_COLUMN_CAP: usize = 8;
/// Widest the Source column is drawn, in characters.
pub const SOURCE_COLUMN_CAP: usize = 32;
/// Widest the Summary column is drawn, in characters: the FR-038 cap of 80
/// plus the trailing `…`.
pub const SUMMARY_COLUMN_CAP: usize = 81;
/// The narrowest the Summary column shrinks to when a line has to fit a
/// narrow width.
const SUMMARY_COLUMN_FLOOR: usize = 16;
/// The gap between two plain-text columns, in characters.
const COLUMN_GAP: usize = 2;
/// The width the plain-text frontends render the table at: wide enough for a
/// full table, narrow enough not to wrap on a normal terminal (FR-039).
pub const PLAIN_TEXT_WIDTH: usize = 120;

/// The Summary cell of a `/tools list` row (spec `metatoolspec` FR-038).
///
/// One line from a tool's description: every newline, tab and `|` collapses to
/// a space, the first sentence is taken (up to the first `.`, `!` or `?`), and
/// the result is cut at 80 characters with a trailing `…`; an empty description
/// (or one of only whitespace) yields `(no description)`.
///
/// The rule lives in one place -
/// [`codemason_agent::tool::lazy_load::summary`], which `tool_search` also
/// returns as a candidate's summary - so the two surfaces cannot drift apart.
///
/// # Arguments
///
/// * `description` - the tool's full description.
///
/// # Returns
///
/// The one-line Summary cell, never empty and never longer than the cap plus
/// the ellipsis.
#[must_use]
pub fn summary_cell(description: &str) -> String {
    codemason_agent::tool::lazy_load::summary(description)
}

/// A row's model status (spec `metatoolspec` FR-017): the status word the
/// Status column prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolStatus {
    /// In the base set (a core tool or a meta-tool).
    Sent,
    /// Advertised from the first request by `tools.lazy_load.always_load`.
    Pinned,
    /// Appended to the adopted set this epoch by `load_tools`.
    Loaded,
    /// Reachable through `tool_search` and `load_tools`, not advertised.
    Deferred,
    /// Withheld by a filter.
    NotSent,
}

impl ToolStatus {
    /// The status word the Status column prints: `sent`, `pinned`, `loaded`,
    /// `deferred` or `not sent`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Pinned => "pinned",
            Self::Loaded => "loaded",
            Self::Deferred => "deferred",
            Self::NotSent => "not sent",
        }
    }

    /// The colour the status word is drawn in (FR-037): `not sent` is the error
    /// colour, `deferred` the warning colour, `pinned` and `loaded` muted, and
    /// `sent` the default text colour (`None`).
    #[must_use]
    pub const fn theme_color(self) -> Option<ThemeColor> {
        match self {
            Self::Sent => None,
            Self::Pinned | Self::Loaded => Some(ThemeColor::Muted),
            Self::Deferred => Some(ThemeColor::Warning),
            Self::NotSent => Some(ThemeColor::Error),
        }
    }

    /// The table status of a parsed report row.
    #[must_use]
    pub const fn from_model_status(status: ToolModelStatus) -> Self {
        match status {
            ToolModelStatus::Sent => Self::Sent,
            ToolModelStatus::Pinned => Self::Pinned,
            ToolModelStatus::Loaded => Self::Loaded,
            ToolModelStatus::Deferred => Self::Deferred,
            ToolModelStatus::NotSent => Self::NotSent,
        }
    }

    /// The status a filter word names (case-insensitive, the exact phrase):
    /// `sent`, `pinned`, `loaded`, `deferred` or `not sent`, or `None` when the
    /// word is not a status (spec `metatoolspec` FR-036).
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "sent" => Some(Self::Sent),
            "pinned" => Some(Self::Pinned),
            "loaded" => Some(Self::Loaded),
            "deferred" => Some(Self::Deferred),
            "not sent" => Some(Self::NotSent),
            _ => None,
        }
    }
}

/// The number of rows carrying each status.
///
/// Accumulated in the same pass that builds the sections, so the FR-035 summary
/// line and the table's own row counts are equal by construction (FR-041).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusCounts {
    /// Rows reading `sent`.
    pub sent: usize,
    /// Rows reading `pinned`.
    pub pinned: usize,
    /// Rows reading `loaded`.
    pub loaded: usize,
    /// Rows reading `deferred`.
    pub deferred: usize,
    /// Rows reading `not sent`.
    pub not_sent: usize,
}

impl StatusCounts {
    /// The number of rows counted across every status.
    #[must_use]
    pub fn total(&self) -> usize {
        self.sent + self.pinned + self.loaded + self.deferred + self.not_sent
    }

    /// Count one row's status.
    fn record(&mut self, status: ToolStatus) {
        match status {
            ToolStatus::Sent => self.sent += 1,
            ToolStatus::Pinned => self.pinned += 1,
            ToolStatus::Loaded => self.loaded += 1,
            ToolStatus::Deferred => self.deferred += 1,
            ToolStatus::NotSent => self.not_sent += 1,
        }
    }

    /// The statuses present (non-zero counts), in the FR-035 order: `sent`,
    /// `pinned`, `loaded`, `deferred`, `not sent`.
    #[must_use]
    pub fn present(&self) -> Vec<(ToolStatus, usize)> {
        [
            (ToolStatus::Sent, self.sent),
            (ToolStatus::Pinned, self.pinned),
            (ToolStatus::Loaded, self.loaded),
            (ToolStatus::Deferred, self.deferred),
            (ToolStatus::NotSent, self.not_sent),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
    }
}

/// One row of the grouped table: the four columns of FR-034.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRow {
    /// The registered tool name (column 1, Tool).
    pub name: String,
    /// The model status word (column 2, Status).
    pub status: ToolStatus,
    /// `internal`, `mcp:<id>` or `plugin:<id>` (column 3, Source).
    pub source: String,
    /// The one-line summary cell built from the description (column 4, Summary).
    pub summary: String,
    /// The tool's full description, kept for the row's hover/expand view.
    pub description: String,
}

/// One bundle section of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSection {
    /// The bundle name: `core`, a permission family, `mcp:<id>`, `plugin:<id>`
    /// or `other`.
    pub name: String,
    /// The section's rows, ordered by tool name.
    pub rows: Vec<ToolRow>,
}

impl ToolSection {
    /// The section heading: its bundle name and row count, e.g.
    /// `git - 19 tools` (FR-034).
    #[must_use]
    pub fn heading(&self) -> String {
        format!(
            "{} - {} tool{}",
            self.name,
            self.rows.len(),
            if self.rows.len() == 1 { "" } else { "s" }
        )
    }
}

/// The grouped, fixed-column `/tools list` model (FR-034, FR-035, FR-041).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolTableView {
    /// The total number of tools in the report before any filter - the
    /// summary line's `of N`. Equal to the row count when no filter is applied.
    pub total: usize,
    /// The row counts of each status, from the same rows as `sections` (the
    /// matching rows only, once [`Self::filtered`] has narrowed the view).
    pub counts: StatusCounts,
    /// The bundle sections in FR-034 order.
    pub sections: Vec<ToolSection>,
    /// The filter this view was narrowed by, when one was applied.
    pub filter: Option<String>,
}

impl ToolTableView {
    /// Build the grouped view from the `/tools list` report rows (FR-034).
    ///
    /// Rows are grouped by the bundle each row carries; a row with no bundle
    /// falls into the section its source implies (`mcp:<id>`, `plugin:<id>`)
    /// and otherwise `other`, so every row lands in exactly one section, never
    /// empty. Sections are ordered `core`, the permission families
    /// alphabetically, then `mcp:*`, then `plugin:*`, and the rows inside a
    /// section are ordered by tool name. `counts` is accumulated in the same
    /// pass, so the summary line and the sections cannot disagree (FR-041).
    ///
    /// # Arguments
    ///
    /// * `rows` - the report's rows, as [`split_tool_list`](crate::message_blocks::split_tool_list)
    ///   parses them.
    ///
    /// # Returns
    ///
    /// The grouped view, built once per command.
    #[must_use]
    pub fn build(rows: &[ToolListRow]) -> Self {
        let mut counts = StatusCounts::default();
        let mut by_section: BTreeMap<String, Vec<ToolRow>> = BTreeMap::new();
        for row in rows {
            let status = ToolStatus::from_model_status(row.status);
            counts.record(status);
            by_section
                .entry(bundle_for(row))
                .or_default()
                .push(ToolRow {
                    name: row.name.clone(),
                    status,
                    source: row.source.clone(),
                    summary: summary_cell(&row.description),
                    description: row.description.clone(),
                });
        }
        let mut sections: Vec<ToolSection> = by_section
            .into_iter()
            .map(|(name, mut rows)| {
                rows.sort_by(|a, b| a.name.cmp(&b.name));
                ToolSection { name, rows }
            })
            .collect();
        sections.sort_by(|a, b| {
            section_rank(&a.name)
                .cmp(&section_rank(&b.name))
                .then_with(|| a.name.cmp(&b.name))
        });
        Self {
            total: rows.len(),
            counts,
            sections,
            filter: None,
        }
    }

    /// Narrow the view to the rows that match `filter` (FR-036).
    ///
    /// The filter is read in this order of specificity:
    ///
    /// 1. a bundle name, exact and case-insensitive (`git`, `mcp:files`) -
    ///    the whole section is kept, so `/tools list git` lists the git bundle
    ///    and not every tool whose name happens to contain `git`;
    /// 2. a status word, the exact phrase and case-insensitive (`sent`,
    ///    `pinned`, `loaded`, `deferred`, `not sent`) - the rows of that
    ///    status, in their FR-034 sections;
    /// 3. a case-insensitive substring of a tool name (`log` matches
    ///    `git_log`) - the matching rows, in their FR-034 sections.
    ///
    /// A section left with no row is dropped, and a filter matching no row at
    /// all returns `None`. `total` still names the unfiltered report size, so
    /// the summary line can state `Showing <matched> of <total> tools`.
    ///
    /// # Arguments
    ///
    /// * `filter` - the user's filter argument.
    ///
    /// # Returns
    ///
    /// The narrowed view, or `None` when nothing matched (the caller reports
    /// the usage error and changes nothing).
    #[must_use]
    pub fn filtered(&self, filter: &str) -> Option<Self> {
        let needle = filter.trim();
        if needle.is_empty() {
            return None;
        }
        let lower = needle.to_ascii_lowercase();
        // 1. A bundle name selects that bundle's section whole.
        let mut sections: Vec<ToolSection> = self
            .sections
            .iter()
            .filter(|section| section.name.eq_ignore_ascii_case(needle))
            .cloned()
            .collect();
        // 2. A status word selects the rows carrying it.
        if sections.is_empty()
            && let Some(status) = ToolStatus::parse(needle)
        {
            sections = self
                .sections
                .iter()
                .filter_map(|section| {
                    let rows: Vec<ToolRow> = section
                        .rows
                        .iter()
                        .filter(|row| row.status == status)
                        .cloned()
                        .collect();
                    (!rows.is_empty()).then(|| ToolSection {
                        name: section.name.clone(),
                        rows,
                    })
                })
                .collect();
        }
        // 3. Otherwise a case-insensitive substring of a tool name.
        if sections.is_empty() {
            sections = self
                .sections
                .iter()
                .filter_map(|section| {
                    let rows: Vec<ToolRow> = section
                        .rows
                        .iter()
                        .filter(|row| row.name.to_ascii_lowercase().contains(&lower))
                        .cloned()
                        .collect();
                    (!rows.is_empty()).then(|| ToolSection {
                        name: section.name.clone(),
                        rows,
                    })
                })
                .collect();
        }
        if sections.is_empty() {
            return None;
        }
        let mut counts = StatusCounts::default();
        for row in sections.iter().flat_map(|section| section.rows.iter()) {
            counts.record(row.status);
        }
        Some(Self {
            total: self.total,
            counts,
            sections,
            filter: Some(needle.to_string()),
        })
    }

    /// The FR-035 summary line: the total number of tools and how many carry
    /// each status present, omitting any status whose count is zero, e.g.
    /// `157 tools - 12 sent, 3 pinned, 4 loaded, 130 deferred, 8 not sent`.
    ///
    /// A filtered view (FR-036) states the match count instead:
    /// `Showing 21 of 157 tools - 21 deferred`.
    ///
    /// The line never begins with `Tools (`, so the FR-030 header guard still
    /// reads the count from the header line alone.
    #[must_use]
    pub fn summary_line(&self) -> String {
        let matched = self.counts.total();
        let mut line = match self.filter {
            Some(_) => format!(
                "Showing {matched} of {} {}",
                self.total,
                if self.total == 1 { "tool" } else { "tools" }
            ),
            None => format!(
                "{} {}",
                self.total,
                if self.total == 1 { "tool" } else { "tools" }
            ),
        };
        let present = self.counts.present();
        if !present.is_empty() {
            line.push_str(" - ");
            let parts: Vec<String> = present
                .iter()
                .map(|(status, count)| format!("{count} {}", status.label()))
                .collect();
            line.push_str(&parts.join(", "));
        }
        line
    }

    /// The FR-039 fixed-width plain-text rendering of the table.
    ///
    /// The summary line, then one header line per section (`git - 19 tools`),
    /// then one line per row with the four columns - Tool, Status, Source and
    /// the FR-038 Summary cell - padded to the widest cell of each column.
    /// Every column is capped, and the columns are narrowed when the whole
    /// table does not fit `width`, so no row wraps onto a second line.
    ///
    /// # Arguments
    ///
    /// * `width` - the widest a line may be, in characters; `usize::MAX` for
    ///   the natural table, bounded only by the column caps.
    ///
    /// # Returns
    ///
    /// The table as plain text, the same text the headless CLI and copy-out
    /// show (FR-039).
    #[must_use]
    pub fn to_text(&self, width: usize) -> String {
        let cut = |text: &str, cap: usize| -> String {
            if text.chars().count() <= cap {
                text.to_string()
            } else {
                let shortened: String = text.chars().take(cap.saturating_sub(1)).collect();
                format!("{}…", shortened.trim_end())
            }
        };
        // The natural width of each column: its widest cell, bounded by the
        // column's cap (`not sent` is the widest status word; the Summary
        // cell is already the FR-038 cap).
        let mut tool_width = "Tool".len();
        let mut status_width = "Status".len();
        let mut source_width = "Source".len();
        let mut summary_width = "Summary".len();
        for row in self.sections.iter().flat_map(|section| section.rows.iter()) {
            tool_width = tool_width.max(cut(&row.name, TOOL_COLUMN_CAP).chars().count());
            status_width = status_width.max(row.status.label().len());
            source_width = source_width.max(cut(&row.source, SOURCE_COLUMN_CAP).chars().count());
            summary_width = summary_width.max(row.summary.chars().count());
        }
        status_width = status_width.min(STATUS_COLUMN_CAP);
        summary_width = summary_width.min(SUMMARY_COLUMN_CAP);
        // Fit the table into `width`: the Summary column gives ground first
        // (down to a short floor), then Tool and Source, so a narrow line is
        // never a wrapped one.
        let mut excess =
            (tool_width + status_width + source_width + summary_width + 3 * COLUMN_GAP)
                .saturating_sub(width);
        if excess > 0 {
            let take = excess.min(summary_width.saturating_sub(SUMMARY_COLUMN_FLOOR));
            summary_width -= take;
            excess -= take;
        }
        while excess > 0 && (tool_width > "Tool".len() || source_width > "Source".len()) {
            if tool_width > "Tool".len() {
                tool_width -= 1;
                excess = excess.saturating_sub(1);
            }
            if excess > 0 && source_width > "Source".len() {
                source_width -= 1;
                excess = excess.saturating_sub(1);
            }
        }
        let gap = " ".repeat(COLUMN_GAP);
        let mut lines = vec![self.summary_line()];
        for section in &self.sections {
            lines.push(String::new());
            lines.push(section.heading());
            for row in &section.rows {
                lines.push(format!(
                    "{:<tool_width$}{gap}{:<status_width$}{gap}{:<source_width$}{gap}{}",
                    cut(&row.name, tool_width),
                    cut(row.status.label(), status_width),
                    cut(&row.source, source_width),
                    cut(&row.summary, summary_width),
                ));
            }
        }
        lines.join("\n")
    }

    /// The block's plain text at the table's natural width: [`Self::to_text`]
    /// with no width budget, bounded only by the column caps.
    #[must_use]
    pub fn plain_text(&self) -> String {
        self.to_text(usize::MAX)
    }
}

/// The bundle a report row belongs to: the bundle the row carries, else the
/// section its source implies, else `other`.
fn bundle_for(row: &ToolListRow) -> String {
    if let Some(bundle) = row.bundle.as_ref().filter(|bundle| !bundle.is_empty()) {
        return bundle.clone();
    }
    if row.source.starts_with(MCP_PREFIX) || row.source.starts_with(PLUGIN_PREFIX) {
        return row.source.clone();
    }
    OTHER_BUNDLE.to_string()
}

/// The section rank of a bundle, matching the bundle catalogue's order: `core`
/// first, then the permission families, then `mcp:*`, then `plugin:*`.
fn section_rank(bundle: &str) -> u8 {
    if bundle == CORE_BUNDLE {
        0
    } else if bundle.starts_with(MCP_PREFIX) {
        2
    } else if bundle.starts_with(PLUGIN_PREFIX) {
        3
    } else {
        1
    }
}
