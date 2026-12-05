//! The `Spec` menu's backend: listing the specs a window can offer, and
//! running the operations the menu's dialogs hand over.
//!
//! The menu's three entries are `/spec create`, `/spec list` and
//! `/spec impl`, but none of them travels as command text: the frontend asks
//! for the data in its own dialog and calls [`App::spec_create_from_menu`](crate::app::App::spec_create_from_menu),
//! [`App::spec_list_from_menu`](crate::app::App::spec_list_from_menu) or [`App::spec_impl_from_menu`](crate::app::App::spec_impl_from_menu) with the answer -
//! the same backends the `/spec` arms call, so the report, the status line and
//! the log entry are identical to a typed command's.
//!
//! [`spec_index`] reads what a dialog needs to offer a choice at all: every
//! spec under the focused session's `specs/` root with its status and title.
//! It is a plain directory read (a dialog draws inside the window's frame,
//! where the async spec manager would need the runtime re-entered around it).
//! It lists each immediate subdirectory holding a readable `SPEC.md`, as
//! `SpecIo::discover_specs` does, except that a `SPEC.md` whose status cannot
//! be read is listed as `Draft` here, where `discover_specs` skips it.

use codemason_specs::SpecIo;
use codemason_specs::spec::{SpecId, SpecStatus};

/// One spec a dialog can list or implement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecEntry {
    /// The spec identifier (its directory name under `specs/`).
    pub id: String,
    /// The spec's current lifecycle status.
    pub status: SpecStatus,
    /// The spec's title, empty when its `SPEC.md` has no H1.
    pub title: String,
}

impl SpecEntry {
    /// Whether `/spec impl` would refuse this spec because it is already done.
    ///
    /// A spec that is `implemented` or `verified` is closed, exactly as
    /// `SpecImplRunner::new` refuses it: a list still shows it, but a picker
    /// does not offer it to implement.
    #[must_use]
    pub fn implementable(&self) -> bool {
        !matches!(self.status, SpecStatus::Implemented | SpecStatus::Verified)
    }

    /// The line a picker shows under the spec's ID: its status, then its title.
    ///
    /// # Returns
    ///
    /// `status - title`, or just the status when the spec has no title.
    #[must_use]
    pub fn hint(&self) -> String {
        let status = self.status.as_str();
        if self.title.is_empty() {
            status.to_string()
        } else {
            format!("{status} - {}", self.title)
        }
    }
}

/// Every spec under `specs_root`, ordered by ID.
///
/// # Arguments
///
/// * `specs_root` - the `specs/` directory of the focused session.
///
/// # Returns
///
/// The specs, ordered by ID; an empty list when the directory does not exist
/// or cannot be read, so a dialog offers nothing rather than failing.
pub fn spec_index(specs_root: &std::path::Path) -> Vec<SpecEntry> {
    let Ok(entries) = std::fs::read_dir(specs_root) else {
        return Vec::new();
    };
    let mut specs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(SpecId::new)
        else {
            continue;
        };
        // One unreadable spec (bad encoding, permissions) must not hide every
        // other spec from the picker, as `SpecIo::discover_specs` decides.
        let Ok(text) = std::fs::read_to_string(path.join("SPEC.md")) else {
            continue;
        };
        specs.push(SpecEntry {
            id: id.as_str().to_string(),
            status: SpecIo::extract_status(&text).unwrap_or(SpecStatus::Draft),
            title: SpecIo::extract_title(&text),
        });
    }
    specs.sort_by(|a, b| a.id.cmp(&b.id));
    specs
}

/// Whether `name` is a well-formed spec identifier.
///
/// The Create dialog checks it before Ok is enabled, so the one rule lives in
/// the spec crate rather than in the frontend.
///
/// # Arguments
///
/// * `name` - the spec name as typed.
///
/// # Returns
///
/// `true` for a name `/spec create` would accept.
#[must_use]
pub fn valid_spec_id(name: &str) -> bool {
    SpecId::new(name.trim()).is_some()
}
