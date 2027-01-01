//! The commands that have no key press of their own to send: catalog actions,
//! ribbon commands and what a confirmed dialog asks to run, the Cleanup pass
//! among them.
//!
//! Dependencies: `egui`, `codemason-app-core` for the commands, [`crate::ribbon`]
//! and the menu actions of [`crate::platform::menu`], and [`crate::dialogs`].

use codemason_app_core::app::UiCommand;
use codemason_app_core::app::cleanup::CleanupReport;

use super::Shell;
use crate::dialogs;
use crate::dock::PaneId;
use crate::panel_windows::TearOff;
use crate::platform::files::FileRequest;
use crate::platform::menu::MenuAction;
use crate::ribbon::RibbonAction;

impl Shell {
    /// Run the catalog action `id` that has no terminal key press: through
    /// `App::run_action` when app-core knows it, else here.
    pub(super) fn run_action(&mut self, ctx: &egui::Context, id: &str) {
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        if sources.runtime.block_on(self.app.run_action(id)) {
            ctx.request_repaint();
            return;
        }
        if let Some(pane) = pane_to_tear_off(id) {
            self.open_own_window(ctx, own_window(pane));
            return;
        }
        if let Some(pane) = pane_to_show(id) {
            self.go_to_tab(ctx, pane);
            return;
        }
        match id {
            "window.bring_back" => self.bring_all_back(ctx),
            "prompt.editor" => self.external_edit.start(ctx, &mut self.app),
            _ => tracing::debug!(action = id, "no handler for the action"),
        }
    }

    /// Run a ribbon or quick access command, as the native menu runs its
    /// commands: a key press through `App::handle_key`, a UI operation
    /// through `App::run_ui_command` (never as `/<command>` text, so it takes
    /// effect instead of being queued behind a running turn), a panel toggle
    /// as its keymap command's key press, and a file dialog through the
    /// window's dialogs. Without attached sources there is no runtime, so key
    /// presses and commands are dropped.
    pub(super) fn run_ribbon_action(&mut self, ctx: &egui::Context, action: RibbonAction) {
        let menu_action = match action {
            RibbonAction::Files(intent) => {
                self.files.ask(FileRequest::new(&self.app, intent));
                return;
            }
            RibbonAction::Menu(menu_action) => menu_action,
        };
        match menu_action {
            // A dialog opens from egui memory alone, so it needs no runtime:
            // the window still answers its ribbon before it is wired up.
            MenuAction::About => dialogs::about::open(ctx),
            MenuAction::CodeIndex => dialogs::code_index::open(ctx),
            MenuAction::Swarm => dialogs::swarm::open(ctx),
            MenuAction::Cleanup => dialogs::cleanup::open(ctx, &self.app),
            MenuAction::Scheduled => dialogs::scheduled::open(ctx, &self.app),
            MenuAction::Websearch => dialogs::websearch::open_for_app(ctx, &self.app),
            MenuAction::Dirs => dialogs::dirs::open_for_app(ctx, &self.app),
            MenuAction::WebsearchTest => {
                // The probe is a live network test, so it needs the runtime the
                // window's sources carry; without one the dialog says so.
                let runtime = self.runtime();
                dialogs::websearch_test::open(ctx, runtime.as_ref());
            }
            MenuAction::Reviews => dialogs::reviews::open_for_app(ctx, &self.app),
            MenuAction::SpecCreate => dialogs::spec_create::open(ctx),
            MenuAction::SpecImplement => {
                let specs_root = self.app.cwd_path.join("specs");
                dialogs::spec_implement::open(ctx, &specs_root);
            }
            MenuAction::ResearchCreate => {
                dialogs::research_create::open(ctx, self.app.research_create_context());
            }
            MenuAction::Command(UiCommand::Template) => {
                // The template picker needs a name, so it asks for one.
                dialogs::template::open(ctx, &self.app);
            }
            MenuAction::Command(UiCommand::WrapIt) => {
                // Wrap it commits, pushes and opens a request, so it asks first
                // (`dialogs::wrap_it::show` runs it once the answer is yes).
                // Without a session there is no checkout to choose a branch of.
                match (self.runtime(), &self.app.session.session_id) {
                    (Some(runtime), Some(_)) => {
                        dialogs::wrap_it::open_for(ctx, &runtime, self.app.branch_directory());
                    }
                    _ => dialogs::wrap_it::open(ctx),
                }
            }
            MenuAction::Command(UiCommand::ReviewIt) => {
                // Review it posts a review on the bound request, so it asks first
                // (`dialogs::review_it::show` runs it once the answer is yes).
                dialogs::review_it::open(ctx);
            }
            // Everything below runs an App method, which `tokio::spawn`s, so
            // it needs the runtime the window's sources carry.
            MenuAction::Key(key) => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                // A chosen command: the ribbon's Stop is an Esc.
                self.app.esc_stops_turn = true;
                runtime.block_on(self.app.handle_key(key));
            }
            MenuAction::Command(command) => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                runtime.block_on(self.app.run_ui_command(command));
            }
            MenuAction::SpecList => {
                let Some(runtime) = self.runtime() else {
                    tracing::debug!(?action, "ribbon command not run");
                    return;
                };
                runtime.block_on(self.app.spec_list_from_menu());
            }
            MenuAction::ResearchList => dialogs::research_list::open(ctx, &mut self.app),
            MenuAction::ResearchCancel => {
                self.app.cancel_latest_research_run();
            }
        }
        ctx.request_repaint();
    }

    /// Run the status-bar service chip's toggle as the ribbon runs its commands.
    pub(super) fn run_service_command(&mut self, ctx: &egui::Context, command: UiCommand) {
        self.run_ribbon_action(ctx, RibbonAction::Menu(MenuAction::Command(command)));
    }

    /// Answer the Scheduled dialog's request, and tell the dialog what happened.
    ///
    /// Each request is app-core's own backend (`App::scheduled_add`,
    /// `App::scheduled_set_enabled`, `App::scheduled_run_now`,
    /// `App::scheduled_delete`), so a click in the dialog changes the same stored
    /// jobs `/scheduled add`, `/scheduled remove`, `/scheduled enable` and
    /// `/scheduled disable` change, and the entries and their state are the
    /// persisted ones rather than a copy the window keeps. The dialog is then re-read
    /// ([`dialogs::scheduled::reload`]), so its cards are the stored rows and the
    /// outcome is on screen beside them.
    ///
    /// **Run now** spawns an agent run, which needs the runtime the window's
    /// sources carry. Without them it reports that rather than appearing to
    /// have started a run.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context.
    /// * `request` - what the dialog asked for.
    pub(super) fn run_scheduled_request(
        &mut self,
        ctx: &egui::Context,
        request: dialogs::scheduled::ScheduledRequest,
    ) {
        use dialogs::scheduled::ScheduledRequest;
        let outcome = match request {
            // The dialog has closed itself; the viewer opens in its place.
            ScheduledRequest::OpenReport(name) => {
                self.app.research_open_from_menu(&name);
                ctx.request_repaint();
                return;
            }
            ScheduledRequest::OpenRun(run) => {
                self.app.request_run_reveal(&run);
                ctx.request_repaint();
                return;
            }
            ScheduledRequest::ReadWorkflows => {
                self.app.read_workflow_choices();
                ctx.request_repaint();
                return;
            }
            // Reads files, so what happened is told in a later frame.
            ScheduledRequest::AddWorkflow {
                id,
                workflow,
                inputs,
                schedule,
            } => {
                let check = self
                    .app
                    .check_workflow_job(&id, &workflow, inputs, &schedule);
                dialogs::scheduled::await_check(ctx, check);
                ctx.request_repaint();
                return;
            }
            ScheduledRequest::Add {
                id,
                agent,
                schedule,
                prompt,
                reset_session,
            } => self
                .app
                .scheduled_add(&id, &agent, &schedule, &prompt, reset_session),
            ScheduledRequest::SetEnabled { key, enabled } => {
                self.app.scheduled_set_enabled(&key, enabled)
            }
            ScheduledRequest::SetResetSession { key, reset_session } => {
                self.app.scheduled_set_reset_session(&key, reset_session)
            }
            ScheduledRequest::Delete(key) => self.app.scheduled_delete(&key),
            ScheduledRequest::Run(key) => match self.runtime() {
                Some(runtime) => runtime.block_on(self.app.scheduled_run_now(&key)),
                None => {
                    Err("The window's runtime is not attached, so no run was started.".to_string())
                }
            },
        };
        dialogs::scheduled::reload(ctx, &self.app, outcome);
        ctx.request_repaint();
    }

    /// Run the **Review it** command, now that its confirmation was answered.
    ///
    /// The command itself is app-core's (`App::review_it` through
    /// `App::run_ui_command`), so the answer reaches the same backend as `/review`
    /// with no argument, and turns reviews on first when they are off; the
    /// difference is only that the person said yes first. Without attached
    /// sources there is no runtime to run it on, so nothing runs.
    pub(super) fn run_review_it(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            tracing::debug!("review it not run");
            return;
        };
        sources
            .runtime
            .block_on(self.app.run_ui_command(UiCommand::ReviewIt));
        ctx.request_repaint();
    }

    /// Run the **Wrap it** command, now that its confirmation was answered.
    ///
    /// The command itself is app-core's ([`App::wrap_it_into`]), so the click
    /// that answers the dialog reaches the same backend as
    /// [`UiCommand::WrapIt`]; the difference is that the person said yes first
    /// and could choose the branch to merge into. A shared branch reaches
    /// [`App::wrap_it_into_confirmed`] instead, which is the only way one is
    /// pushed: the dialog said so in its body (`dialogs::wrap_it::protected_body`)
    /// and the answer carries the branch it named
    /// ([`dialogs::wrap_it::Confirmed::force`]), so app-core wraps the branch the
    /// person actually read about.
    /// Without attached sources there is no runtime to run it on, so nothing
    /// runs.
    pub(super) fn run_wrap_it(&mut self, ctx: &egui::Context, answer: dialogs::wrap_it::Confirmed) {
        let Some(runtime) = self.runtime() else {
            tracing::debug!("wrap it not run");
            return;
        };
        // The branch check is spawned, which needs the runtime.
        let _entered = runtime.enter();
        match answer.force {
            Some(branch) => self.app.wrap_it_into_confirmed(branch, answer.target),
            None => self.app.wrap_it_into(answer.target),
        }
        ctx.request_repaint();
    }

    /// Start removing the cleanup entries the person ticked, and report what
    /// happened.
    ///
    /// The entries travel as values from the dialog, so nothing is parsed from
    /// command text and nothing is queued behind a running turn. The dialog's
    /// Force checkbox travels with them: it is the only way a protected entry - a
    /// worktree a live session uses or one with uncommitted changes, a team
    /// folder a manager drives, an open session holds or whose roster is still
    /// live - is removed ([`App::cleanup_selected_with`]). Without attached
    /// sources there is no runtime to remove them on, so nothing is removed and
    /// every ticked entry is reported as kept, naming the reason.
    ///
    /// The pass is started rather than run here: [`Self::pump_cleanup`] removes
    /// one entry per frame, so the progress modal says what is being removed
    /// instead of the window freezing until every entry is gone.
    pub(super) fn run_cleanup(
        &mut self,
        ctx: &egui::Context,
        choice: dialogs::cleanup::CleanupChoice,
    ) {
        // The Cleanup dialog is still the modal this frame - it closes as it
        // hands over its choice - so the pass's own modal waits for the next
        // frame rather than drawing a second one beside it.
        self.cleanup_started = true;
        if self.sources.is_none() {
            let report = CleanupReport {
                removed: Vec::new(),
                skipped: choice
                    .entries
                    .iter()
                    .map(|entry| format!("{}: no runtime to remove it on", entry.label))
                    .collect(),
            };
            self.app.report_cleanup(&report);
            // Nothing was attempted, so there is a result to read and no pass
            // to watch: the completion modal says why nothing happened.
            dialogs::cleanup_progress::finish(ctx, report);
            return;
        }
        dialogs::cleanup_progress::start(ctx, self.app.cleanup_run(&choice.entries, choice.force));
    }

    /// Remove the next entry of the running Cleanup pass, and finish it into the
    /// completion modal when it has no entries left.
    ///
    /// One entry per frame: each step is a `git worktree remove` or a team
    /// folder's teardown, so the window keeps drawing between them and the
    /// progress modal is what the person sees. A pass that has work left asks
    /// for the next frame itself, so nothing else has to.
    ///
    /// # Returns
    ///
    /// `true` when the pass's modal must not be drawn this frame, because the
    /// pass was started on it and the Cleanup dialog's own frame is still the
    /// one on screen.
    pub(super) fn pump_cleanup(&mut self, ctx: &egui::Context) -> bool {
        if std::mem::take(&mut self.cleanup_started) {
            ctx.request_repaint();
            return true;
        }
        let Some(mut run) = dialogs::cleanup_progress::take_run(ctx) else {
            return false;
        };
        // `run_cleanup` never starts a pass without a runtime; keeping it here
        // rather than dropping it means such a caller reports rather than hangs.
        let Some(sources) = self.sources.as_ref() else {
            dialogs::cleanup_progress::keep_run(ctx, run);
            return false;
        };
        if !run.is_finished() {
            sources
                .runtime
                .block_on(self.app.cleanup_run_step(&mut run));
        }
        if run.is_finished() {
            let report = run.into_report();
            self.app.report_cleanup(&report);
            dialogs::cleanup_progress::finish(ctx, report);
        } else {
            dialogs::cleanup_progress::keep_run(ctx, run);
            ctx.request_repaint();
        }
        false
    }
}

/// The pane that the catalog action `id` brings to the front, in the dock or in its
/// window.
pub(super) fn pane_to_show(id: &str) -> Option<PaneId> {
    match id {
        "view.transcript" => Some(PaneId::Messages),
        "view.workflow" => Some(PaneId::Workflow),
        "view.session_map" => Some(PaneId::SessionMap),
        _ => None,
    }
}

/// The pane that the catalog action `id` shows in a window of its own. The transcript
/// stands for the selected session.
pub(super) fn pane_to_tear_off(id: &str) -> Option<PaneId> {
    match id {
        "window.transcript" => Some(PaneId::Messages),
        "window.workflow" => Some(PaneId::Workflow),
        "window.diff" => Some(PaneId::Diff),
        "window.sessions" => Some(PaneId::Sessions),
        "window.context" => Some(PaneId::Context),
        "window.autofix" => Some(PaneId::Autofix),
        "window.log" => Some(PaneId::Log),
        "window.tasks" => Some(PaneId::Tasks),
        "window.memory" => Some(PaneId::Memory),
        "window.session_map" => Some(PaneId::SessionMap),
        _ => None,
    }
}

/// The request of a command to show `pane` in a window of its own.
const fn own_window(pane: PaneId) -> TearOff {
    TearOff {
        pane,
        pointer: None,
    }
}
