//! The ids of the controls in the settings of the workflow editor. They stay the
//! same when a step, an input or a role gets another name, so that the focus
//! stays where it is ([`own_id`]).
//!
//! Dependencies: `egui`, and `codemason-app-core` for what has a name.

use codemason_app_core::workflow_editor::{Named, Selection};
use egui::Id;

/// What each named thing has instead of its name in the ids of its controls.
#[derive(Debug, Clone, Default)]
struct OwnIds(Vec<(Named, usize)>, usize);

impl OwnIds {
    /// The egui memory slot of them.
    fn slot() -> Id {
        Id::unique("codemason_workflow_settings_own_ids")
    }
}

/// The id under which the controls of `named` are drawn. It stays the same when
/// that is [`renamed`].
pub(super) fn own_id(ctx: &egui::Context, named: &Named) -> Id {
    ctx.data_mut(|d| {
        let OwnIds(known, next) = d.get_temp_mut_or_default::<OwnIds>(OwnIds::slot());
        let found = known.iter().find(|(it, _)| it == named).map(|(_, id)| *id);
        let id = found.unwrap_or_else(|| {
            *next += 1;
            known.push((named.clone(), *next));
            *next
        });
        Id::unique(("codemason_workflow_settings", id))
    })
}

/// The id of the workflow's own controls.
pub(super) fn workflow_id() -> Id {
    Id::unique("codemason_workflow_settings_of_the_workflow")
}

/// The id under which the settings of `selection` keep how far they are scrolled.
pub(in crate::panels::workflow_editor) fn scroll_id(
    ctx: &egui::Context,
    selection: &Selection,
) -> Id {
    match selection {
        Selection::Workflow => workflow_id(),
        Selection::Step(id) => own_id(ctx, &Named::Step(id.clone())),
        Selection::Link(_) => Id::unique("codemason_workflow_settings_of_a_link"),
    }
}

/// The id of the field with the name of `named`.
pub(in crate::panels::workflow_editor) fn name_field_id(ctx: &egui::Context, named: &Named) -> Id {
    own_id(ctx, named).with("name")
}

/// The egui memory slot of the name field to go to.
pub(super) fn next_field_slot() -> Id {
    Id::unique("codemason_workflow_settings_next_field")
}

/// Give the field with the name of `named` the focus in the next frame, and bring
/// it into view.
pub(in crate::panels::workflow_editor) fn go_to_name(ctx: &egui::Context, named: &Named) {
    let id = name_field_id(ctx, named);
    ctx.data_mut(|d| d.insert_temp(next_field_slot(), id));
}

/// Keep the ids of the controls of `from`, which is `to` now.
pub(in crate::panels::workflow_editor) fn renamed(ctx: &egui::Context, from: &Named, to: &Named) {
    ctx.data_mut(|d| {
        let OwnIds(known, _) = d.get_temp_mut_or_default::<OwnIds>(OwnIds::slot());
        known.retain(|(it, _)| it != to);
        for (it, _) in known.iter_mut().filter(|(it, _)| it == from) {
            *it = to.clone();
        }
    });
}
