//! The ids of the controls in the settings of the workflow editor. They stay the
//! same when a step, an input or a role gets another name, so that the focus
//! stays where it is ([`own_id`]).
//!
//! Dependencies: `egui`, and `codemason-app-core` for what has a name.

use codemason_app_core::workflow_editor::{Named, Selection};
use codemason_app_core::workflow_pane::Exit;
use egui::Id;

use crate::workflow_slot::workflow_slot;

/// What each named thing of the open document has instead of its name in the ids
/// of its controls.
#[derive(Debug, Clone, Default)]
struct OwnIds {
    /// Which document it is (`WorkflowEditor::document_number`).
    document: u64,
    known: Vec<(Named, usize)>,
    /// The last one that was given away, in any document.
    last: usize,
}

impl OwnIds {
    /// The egui memory slot of them.
    fn slot(ctx: &egui::Context) -> Id {
        workflow_slot(ctx, Id::unique("codemason_workflow_settings_own_ids"))
    }
}

/// Forget the ids of any other document than `number`. A step of the same name is
/// another one there, so it gets another id.
pub(in crate::panels::workflow_editor) fn use_document(ctx: &egui::Context, number: u64) {
    let slot = OwnIds::slot(ctx);
    ctx.data_mut(|d| {
        let own = d.get_temp_mut_or_default::<OwnIds>(slot);
        if own.document != number {
            own.document = number;
            own.known.clear();
        }
    });
}

/// Forget all ids of the noted workflow, which is closed, and what was chosen for a
/// new link in its settings.
pub(in crate::panels::workflow_editor) fn forget(ctx: &egui::Context) {
    let (slot, next) = (OwnIds::slot(ctx), next_field_slot(ctx));
    let own: OwnIds = ctx.data_mut(|d| d.remove_temp(slot)).unwrap_or_default();
    ctx.data_mut(|d| d.remove::<Id>(next));
    for number in 1..=own.last {
        let id = new_link_id(numbered(ctx, number));
        ctx.data_mut(|d| d.remove::<(Exit, String)>(id));
    }
}

/// The id under which the controls of `named` are drawn. It stays the same when
/// that is [`renamed`].
pub(super) fn own_id(ctx: &egui::Context, named: &Named) -> Id {
    let slot = OwnIds::slot(ctx);
    let id = ctx.data_mut(|d| {
        let OwnIds { known, last, .. } = d.get_temp_mut_or_default::<OwnIds>(slot);
        let found = known.iter().find(|(it, _)| it == named).map(|(_, id)| *id);
        found.unwrap_or_else(|| {
            *last += 1;
            known.push((named.clone(), *last));
            *last
        })
    });
    numbered(ctx, id)
}

/// The id of the controls that were given this number. Each workflow counts for itself.
fn numbered(ctx: &egui::Context, number: usize) -> Id {
    workflow_slot(ctx, Id::unique(("codemason_workflow_settings", number)))
}

/// The id of the choice of a new link from the step whose own id is `own`, and the
/// egui memory slot of what is chosen there.
pub(super) fn new_link_id(own: Id) -> Id {
    own.with("new link")
}

/// The id of the workflow's own controls.
pub(super) fn workflow_id(ctx: &egui::Context) -> Id {
    let id = Id::unique("codemason_workflow_settings_of_the_workflow");
    workflow_slot(ctx, id)
}

/// The id under which the settings of `selection` keep how far they are scrolled.
pub(in crate::panels::workflow_editor) fn scroll_id(
    ctx: &egui::Context,
    selection: &Selection,
) -> Id {
    match selection {
        Selection::Workflow => workflow_id(ctx),
        Selection::Step(id) => own_id(ctx, &Named::Step(id.clone())),
        Selection::Link(_) => {
            workflow_slot(ctx, Id::unique("codemason_workflow_settings_of_a_link"))
        }
    }
}

/// The id of the field with the name of `named`.
pub(in crate::panels::workflow_editor) fn name_field_id(ctx: &egui::Context, named: &Named) -> Id {
    own_id(ctx, named).with("name")
}

/// The egui memory slot of the name field to go to.
pub(super) fn next_field_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_settings_next_field"))
}

/// Give the field with the name of `named` the focus in the next frame, and bring
/// it into view.
pub(in crate::panels::workflow_editor) fn go_to_name(ctx: &egui::Context, named: &Named) {
    let id = name_field_id(ctx, named);
    let slot = next_field_slot(ctx);
    ctx.data_mut(|d| d.insert_temp(slot, id));
}

/// Keep the ids of the controls of `from`, which is `to` now.
pub(in crate::panels::workflow_editor) fn renamed(ctx: &egui::Context, from: &Named, to: &Named) {
    let slot = OwnIds::slot(ctx);
    ctx.data_mut(|d| {
        let OwnIds { known, .. } = d.get_temp_mut_or_default::<OwnIds>(slot);
        known.retain(|(it, _)| it != to);
        for (it, _) in known.iter_mut() {
            if it == from {
                *it = to.clone();
            } else if let (Named::Field { step, .. }, Named::Step(from), Named::Step(to)) =
                (it, from, to)
                && step == from
            {
                // The fields of its form stay the same as well.
                step.clone_from(to);
            }
        }
    });
}
