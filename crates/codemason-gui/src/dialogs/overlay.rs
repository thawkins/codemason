//! The dialogs that the App does not know: which of them are open, and which belong to
//! the session they were opened for.
//!
//! Dependencies: `egui`, whose memory holds the state of each, and the dialogs.

use super::{
    about, cleanup, cleanup_progress, code_index, diff_view, dirs, image_view, memory_edit,
    research_create, research_list, research_plan, review_it, reviews, scheduled, spec_create,
    spec_implement, swarm, template, trust_folder, websearch, websearch_test, workflow_cancel,
    wrap_it,
};

/// A dialog of the frontend that stops every window but the one that shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Overlay {
    About,
    CodeIndex,
    Swarm,
    Cleanup,
    CleanupProgress,
    SpecCreate,
    SpecImplement,
    ResearchCreate,
    ResearchPlan,
    ResearchList,
    Scheduled,
    DiffView,
    ImageView,
    Template,
    MemoryEdit,
    WrapIt,
    ReviewIt,
    Reviews,
    Websearch,
    WebsearchTest,
    Dirs,
    TrustFolder,
    WorkflowCancel,
}

impl Overlay {
    /// The open ones.
    pub(super) fn open(ctx: &egui::Context) -> impl Iterator<Item = Self> + use<> {
        [
            (Self::About, about::is_open(ctx)),
            (Self::CodeIndex, code_index::is_open(ctx)),
            (Self::Swarm, swarm::is_open(ctx)),
            (Self::Cleanup, cleanup::is_open(ctx)),
            (Self::CleanupProgress, cleanup_progress::is_open(ctx)),
            (Self::SpecCreate, spec_create::is_open(ctx)),
            (Self::SpecImplement, spec_implement::is_open(ctx)),
            (Self::ResearchCreate, research_create::is_open(ctx)),
            (Self::ResearchPlan, research_plan::is_open(ctx)),
            (Self::ResearchList, research_list::is_open(ctx)),
            (Self::Scheduled, scheduled::is_open(ctx)),
            (Self::DiffView, diff_view::is_open(ctx)),
            (Self::ImageView, image_view::shown(ctx).is_some()),
            (Self::Template, template::is_open(ctx)),
            (Self::MemoryEdit, memory_edit::is_open(ctx)),
            (Self::WrapIt, wrap_it::is_open(ctx)),
            (Self::ReviewIt, review_it::is_open(ctx)),
            (Self::Reviews, reviews::is_open(ctx)),
            (Self::Websearch, websearch::is_open(ctx)),
            (Self::WebsearchTest, websearch_test::is_open(ctx)),
            (Self::Dirs, dirs::is_open(ctx)),
            (Self::TrustFolder, trust_folder::is_open(ctx)),
            // That of a workflow's own window stops only that one.
            (
                Self::WorkflowCancel,
                workflow_cancel::is_open_in(ctx, egui::ViewportId::ROOT),
            ),
        ]
        .into_iter()
        .filter_map(|(overlay, is_open)| is_open.then_some(overlay))
    }

    /// How an overlay is closed that is bound to the session it was opened for, without
    /// doing anything: as with Escape. `None` for one that names what it acts on, or
    /// acts on the whole program.
    fn closer_of_bound(self) -> Option<fn(&egui::Context)> {
        match self {
            Self::Swarm => Some(swarm::close),
            // It reports to the session. A pass that runs already has its own dialog.
            Self::Cleanup => Some(cleanup::close),
            Self::SpecCreate => Some(spec_create::close),
            Self::SpecImplement => Some(spec_implement::close),
            Self::ResearchCreate => Some(research_create::close),
            Self::ResearchList => Some(research_list::close),
            // It offers the agents of the session's project, and runs and opens there.
            Self::Scheduled => Some(scheduled::close),
            Self::Template => Some(template::close),
            Self::WrapIt => Some(wrap_it::close),
            Self::ReviewIt => Some(review_it::close),
            // The project is opened for the session that has chosen the folder.
            Self::TrustFolder => Some(trust_folder::close),
            Self::About
            | Self::CodeIndex
            | Self::CleanupProgress
            | Self::ResearchPlan
            | Self::DiffView
            | Self::ImageView
            | Self::MemoryEdit
            | Self::Reviews
            | Self::Websearch
            | Self::WebsearchTest
            | Self::Dirs
            | Self::WorkflowCancel => None,
        }
    }
}

/// Close the open overlays that are bound to the session they were opened for, without
/// doing anything.
pub(super) fn close_bound(ctx: &egui::Context) {
    for close in Overlay::open(ctx).filter_map(Overlay::closer_of_bound) {
        close(ctx);
    }
}
