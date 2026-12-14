//! Requirement-quality checklists (`specs/<id>/checklists/*.md`).
//!
//! A checklist asks whether the *requirements* are complete, unambiguous and
//! measurable ("unit tests for English"), not whether the code works.
//! `/spec checklist` has the agent write one; `/spec impl` refuses to start
//! while any item is unticked, unless the user passes `--ignore-checklists`.
//! Only the user ticks items: neither command ever marks one done.
//!
//! An item is a Markdown task-list line, `- [ ] text` or `* [ ] text`; `[x]`
//! and `[X]` are ticked. Lines inside code fences are ignored.

use std::path::Path;

use crate::error::SpecError;

/// Name of the directory, inside a spec directory, that holds checklists.
pub const CHECKLISTS_DIR: &str = "checklists";

/// One unticked checklist item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecklistItem {
    /// File name inside `checklists/`, e.g. `security.md`.
    pub file: String,
    /// 1-based line number in that file.
    pub line: usize,
    /// The item text after the checkbox.
    pub text: String,
}

/// Return the unticked items in one checklist file's content.
///
/// # Arguments
/// * `file` - the file name recorded on each item.
/// * `content` - the file's Markdown.
pub fn unchecked_items(file: &str, content: &str) -> Vec<ChecklistItem> {
    let mut in_fence = false;
    content
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let t = line.trim_start();
            if t.starts_with("```") {
                in_fence = !in_fence;
                return None;
            }
            if in_fence {
                return None;
            }
            let text = t
                .strip_prefix("- [ ]")
                .or_else(|| t.strip_prefix("* [ ]"))?;
            Some(ChecklistItem {
                file: file.to_string(),
                line: i + 1,
                text: text.trim().to_string(),
            })
        })
        .collect()
}

/// Read every `*.md` file in `<spec_dir>/checklists/`, in file-name order,
/// and return their unticked items. A missing directory means no items.
///
/// # Errors
/// Returns [`SpecError::Io`] when the directory or a file cannot be read.
pub fn load_unchecked(spec_dir: &Path) -> Result<Vec<ChecklistItem>, SpecError> {
    let dir = spec_dir.join(CHECKLISTS_DIR);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
        .collect();
    files.sort();
    let mut items = Vec::new();
    for path in files {
        let content = std::fs::read_to_string(&path)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        items.extend(unchecked_items(&name, &content));
    }
    Ok(items)
}

/// The checklist file name for a focus: `requirements.md` with none,
/// otherwise the focus lower-cased with every run of other characters turned
/// into one `-` (so a focus cannot name a path outside `checklists/`).
/// Returns `None` when the focus has no letters or digits.
pub fn checklist_file_name(focus: Option<&str>) -> Option<String> {
    let Some(focus) = focus else {
        return Some("requirements.md".to_string());
    };
    let slug = focus
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-");
    (!slug.is_empty()).then(|| format!("{slug}.md"))
}

/// The default `checklists/requirements.md` seeded for a new spec when
/// `sdd.quality_checklists` is on. Every item starts unticked.
pub fn default_requirements_checklist(title: &str) -> String {
    format!(
        "# Requirements checklist: {title}\n\n\
         Tick each item once the requirements in SPEC.md satisfy it. \
         `/spec impl` will not start while an item is unticked.\n\n\
         - [ ] CHK001 Does every requirement use EARS notation with one testable \"shall\"? [Clarity]\n\
         - [ ] CHK002 Does each requirement have a measurable pass/fail criterion? [Measurability]\n\
         - [ ] CHK003 Is every feature the user asked for captured, with no speculative extras? [Completeness]\n\
         - [ ] CHK004 Are error, empty and limit cases specified, not only the happy path? [Coverage]\n\
         - [ ] CHK005 Are all `[NEEDS CLARIFICATION]` markers resolved? [Ambiguity]\n"
    )
}

/// Format the message `/spec impl` prints when unticked items block it.
pub fn format_blocking_items(spec_id: &str, items: &[ChecklistItem]) -> String {
    let mut out = format!(
        "`{spec_id}` has {} unticked checklist item(s); implementation has not started.\n\n",
        items.len()
    );
    for item in items {
        out.push_str(&format!(
            "- checklists/{}:{} {}\n",
            item.file, item.line, item.text
        ));
    }
    out.push_str(&format!(
        "\nTick each item in `specs/{spec_id}/checklists/` once SPEC.md satisfies it, \
         or run `/spec impl {spec_id} --ignore-checklists` to start anyway.\n"
    ));
    out
}
