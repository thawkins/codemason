//! The **Wrap it** confirmation: the Agent tab's entry asks before it runs.
//!
//! The ribbon ([`crate::ribbon`]) opens this dialog instead of running
//! [`codemason_app_core::app::UiCommand::WrapIt`] straight away, because a Wrap
//! it press commits the session's work, pushes its branch and opens a pull
//! request: a click that lands by mistake must not start any of it. The dialog
//! itself is [`Confirmation`]: Confirm (or Enter) closes it and runs the
//! command ([`show`] returns `true`); Cancel, Esc or a click outside closes it
//! and runs nothing.
//!
//! The dialog also asks which branch the pull request merges into. The choices
//! come from git ([`wrap_targets`]), which runs on the runtime: until they are
//! there the dialog says so and cannot be confirmed. When there is nothing to
//! choose, the selector is left out and the command decides as it always did.
//!
//! A checkout on a shared branch - `main`, `master`, `devel` or the remote's own
//! default branch - gets one more line of body: [`protected_body`] names the
//! branch and the branch the request would merge into, and the answer says the
//! person meant it ([`Confirmed::force`]). Without that answer the command
//! refuses there (`codemason_app_core::app::wrap_it::WrapVerdict::Protected`).
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, `tokio` (the read of the branches), and this crate's Material components and palette.

use std::path::PathBuf;

use codemason_app_core::app::wrap_it::{WrapTargets, wrap_targets};
use egui::Id;
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::dialogs::command_confirm::Confirmation;
use crate::material::dialog::dialog_body;
use crate::material::select::{is_menu_open, select};
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const WRAP_IT_TITLE: &str = "Wrap this session up?";

/// What the command is about to do, in the dialog's own words.
pub const WRAP_IT_BODY: &str = "This asks the focused session to commit the changes it made, push \
     the branch and open the pull request. Only work this session did should end \
     up in the commit.";

/// The button that runs the command. It is not "Wrap it": that is the ribbon
/// entry's own label, and the two must stay distinguishable on screen and in
/// the accessibility tree.
pub const CONFIRM_WRAP_IT: &str = "Yes, wrap it";

/// The button that closes the dialog without running anything.
pub const CANCEL_WRAP_IT: &str = "Cancel";

/// The hint under the actions, naming the keys.
pub const WRAP_IT_HINT: &str = "Enter wraps it up  Esc cancels";

/// Label of the selector of the branch the pull request merges into.
pub const TARGET_LABEL: &str = "Merge into";

/// Shown in place of the selector while the branches are read.
pub const READING_TARGETS: &str = "Reading the branches to merge into...";

/// The body shown when the checkout is on a shared branch: what wrapping it
/// pushes, and where the request goes, so the answer is given knowingly.
///
/// # Arguments
///
/// * `branch` - the shared branch the checkout is on.
/// * `target` - the branch the request merges into, when there is one to show.
#[must_use]
pub fn protected_body(branch: &str, target: Option<&str>) -> String {
    let merge = match target {
        Some(target) => format!(", with the pull request merging it into `{target}`"),
        None => String::new(),
    };
    format!(
        "`{branch}` is a shared branch, so this commits and pushes `{branch}` itself{merge}. \
         Continue only if that is what you mean: a shared branch is normally pushed by hand."
    )
}

/// The answer to a confirmed dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmed {
    /// The branch to merge into, or `None` when there was nothing to choose.
    pub target: Option<String>,
    /// The shared branch the body named, when it named one
    /// ([`protected_body`]): the person said to wrap that branch anyway
    /// ([`codemason_app_core::app::App::wrap_it_into_confirmed`]), and app-core
    /// refuses the wrap if the checkout is on another one by then.
    pub force: Option<String>,
}

/// The choice of the branch to merge into, kept in egui memory while the dialog
/// is open.
#[derive(Clone)]
struct TargetChoice {
    /// What the press can do, `None` until it was read. A closed channel without
    /// an answer is a read that did not finish, which leaves nothing to choose.
    targets: watch::Receiver<Option<WrapTargets>>,
    /// Index of the chosen branch.
    selected: usize,
    /// Whether the shared-branch warning has been on screen for a frame. The
    /// frame it first appears is not an answer: nobody has read it yet.
    warning_shown: bool,
}

impl TargetChoice {
    /// The branch the checkout is on and the branches to choose from, or `None`
    /// while they are read.
    fn read(&self) -> Option<WrapTargets> {
        let targets = self.targets.borrow().clone();
        targets.or_else(|| {
            self.targets
                .has_changed()
                .is_err()
                .then(WrapTargets::default)
        })
    }
}

/// The egui memory slot of the [`TargetChoice`].
fn choice_id() -> Id {
    Id::unique("codemason_wrap_it_target")
}

/// The dialog's texts and keys.
const DIALOG: Confirmation = Confirmation::new(
    "codemason_wrap_it",
    "codemason_wrap_it_modal",
    WRAP_IT_TITLE,
    WRAP_IT_BODY,
    CONFIRM_WRAP_IT,
    CANCEL_WRAP_IT,
    WRAP_IT_HINT,
);

/// Open the **Wrap it** confirmation without a choice of the target branch.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn open(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<TargetChoice>(choice_id()));
    DIALOG.open(ctx);
}

/// Open the **Wrap it** confirmation and start to read the branches it offers.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `runtime` - where git runs, so that the window does not wait for it.
/// * `dir` - the checkout of the focused session.
pub fn open_for(ctx: &egui::Context, runtime: &Handle, dir: PathBuf) {
    let (sender, targets) = watch::channel(None);
    let choice = TargetChoice {
        targets,
        selected: 0,
        warning_shown: false,
    };
    ctx.data_mut(|d| d.insert_temp(choice_id(), choice));
    DIALOG.open(ctx);
    let ctx = ctx.clone();
    runtime.spawn(async move {
        // The dialog can be gone by now; its receiver then keeps the value unread.
        sender.send_replace(Some(wrap_targets(dir).await));
        ctx.request_repaint();
    });
}

/// Whether the confirmation is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    DIALOG.is_open(ctx)
}

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    DIALOG.close(ctx);
}

/// Draw the confirmation while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// The answer when the person confirmed this frame (the dialog is then closed
/// and the caller runs the command), else `None`.
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<Confirmed> {
    if !is_open(ctx) {
        return None;
    }
    let Some(mut choice) = ctx.data(|d| d.get_temp::<TargetChoice>(choice_id())) else {
        return DIALOG.show(ctx, palette).then_some(Confirmed {
            target: None,
            force: None,
        });
    };
    let targets = choice.read();
    // The branch the selector shows, read before the frame draws it: a click
    // that changes it and the click that confirms it are never the same frame.
    let chosen = targets
        .as_ref()
        .and_then(|targets| targets.branches.get(choice.selected).cloned());
    // A shared branch is pushed only when the person says so, so the dialog names
    // it and the branch the request merges into.
    let shared = targets
        .as_ref()
        .filter(|targets| targets.protected)
        .and_then(|targets| targets.branch.as_deref());
    // The dialog's own words stay: the shared-branch warning adds to what the press
    // does, it does not replace the ask to commit only this session's own work.
    let warning = shared.map(|branch| {
        format!(
            "{WRAP_IT_BODY}\n\n{}",
            protected_body(branch, chosen.as_deref())
        )
    });
    // The body changes when the read lands on a shared branch. That frame is the
    // first one showing the warning, and the frame that opened the dialog was long
    // ago, so its opening-frame guard is spent: neither the button nor `Enter` may
    // answer it until the person has read what it says.
    let first_warning_frame = warning.is_some() && !choice.warning_shown;
    if first_warning_frame {
        choice.warning_shown = true;
    }
    let dialog = match &warning {
        Some(body) => DIALOG.with_body(body),
        None => DIALOG,
    };
    let confirmed = dialog.show_with(
        ctx,
        palette,
        targets.is_some() && !first_warning_frame,
        |ui| {
            let Some(targets) = &targets else {
                dialog_body(ui, palette, READING_TARGETS);
                return false;
            };
            if targets.branches.is_empty() {
                return false;
            }
            let id = choice_id();
            // Read before and after the select is drawn: the Enter that takes an
            // option closes the menu, and the one that opens it moves the focus from
            // the field to an option.
            let was_menu_open = is_menu_open(ui.ctx(), id);
            let names: Vec<&str> = targets.branches.iter().map(String::as_str).collect();
            let field = select(ui, palette, id, TARGET_LABEL, &names, &mut choice.selected);
            ui.add_space(space::XL);
            was_menu_open || is_menu_open(ui.ctx(), id) || field.has_focus()
        },
    );
    ctx.data_mut(|d| d.insert_temp(choice_id(), choice));
    confirmed.then_some(Confirmed {
        target: chosen,
        force: shared.map(str::to_string),
    })
}
