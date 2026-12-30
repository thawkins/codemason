//! The dialogs and modals that a window draws over what it shows, and what their
//! answers run. The App has the session of that window meanwhile.
//!
//! Dependencies: `egui`, the dialogs of [`crate::dialogs`] and
//! [`crate::platform::files`] for a trusted folder.

use super::Shell;
use crate::dialogs;
use crate::palette::Palette;
use crate::platform::files;

impl Shell {
    /// Draw the dialogs and modals that lie over the window being drawn, and run
    /// what they ask for.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context.
    /// * `palette` - the colours of the frame.
    pub(super) fn show_overlays(&mut self, ctx: &egui::Context, palette: &Palette) {
        // The quit confirmation is the outermost modal, so it is drawn in
        // place of every overlay that would otherwise paint over it or take
        // the keys it needs. Their state is untouched and they come back when
        // the question is answered. The same goes for a question of the
        // workflow editor, and the one about all workflows before quitting.
        let is_asking = self.app.quit_confirm_open || dialogs::has_own_keyboard(&self.app);
        if !is_asking {
            dialogs::diff_view::show(ctx, &mut self.app, palette);
            dialogs::about::show(ctx, palette);
            dialogs::code_index::show(ctx, &self.app, palette);
            if let Some(goal) = dialogs::swarm::show(ctx, palette) {
                self.app.start_swarm(&goal, None);
            }
            if let Some(answer) = dialogs::wrap_it::show(ctx, palette) {
                self.run_wrap_it(ctx, answer);
            }
            if dialogs::review_it::show(ctx, palette) {
                self.run_review_it(ctx);
            }
            if let Some(choice) = dialogs::cleanup::show(ctx, palette) {
                self.run_cleanup(ctx, choice);
            }
            dialogs::scheduled::settle_check(ctx, &mut self.app);
            if let Some(request) = dialogs::scheduled::show(ctx, &self.app, palette) {
                self.run_scheduled_request(ctx, request);
            }
            dialogs::websearch::show(ctx, &mut self.app, palette);
            dialogs::dirs::show(ctx, &mut self.app, palette);
            dialogs::websearch_test::show(ctx, palette);
            // The trust-folder confirmation is drawn last of the File-tab
            // dialogs so it sits above the Dirs dialog it may have been
            // reached through.
            if let Some((folder, intent)) = dialogs::trust_folder::show(ctx, &mut self.app, palette)
            {
                files::run_trusted(&mut self.app, intent, &folder);
            }
            dialogs::reviews::show(ctx, &mut self.app, palette);
            dialogs::workflow_cancel::show(ctx, &mut self.app, palette);
            if let Some(spec) = dialogs::spec_create::show(ctx, palette)
                && let Some(sources) = self.sources.as_ref()
            {
                sources.runtime.block_on(self.app.spec_create_from_menu(
                    &spec.name,
                    &spec.requirement,
                    spec.from_research,
                    spec.folder,
                ));
            }
            if let Some(pick) = dialogs::spec_implement::show(ctx, palette)
                && let Some(sources) = self.sources.as_ref()
            {
                sources
                    .runtime
                    .block_on(self.app.spec_impl_from_menu(&pick.id));
            }
            if let Some(create) = dialogs::research_create::show(ctx, palette) {
                self.app.research_create_from_menu(&create);
            }
            if let Some(action) = dialogs::research_list::show(ctx, &self.app) {
                // The row's action is app-core's own backend, so it runs the
                // same `/research update`, `continue`, `open`, `archive`,
                // `unarchive` or `delete` a typed command runs - with the item's name as a
                // value, never as command text. Open folder and Copy path are
                // the window's own.
                match action.kind {
                    dialogs::research_list::ResearchActionKind::Update => {
                        self.app.research_update_from_menu(&action.name);
                    }
                    dialogs::research_list::ResearchActionKind::Track { folder } => {
                        if !self.app.research_refuse_elsewhere(&action.name, &folder) {
                            self.app.research_track_from_menu(&action.name);
                        }
                    }
                    dialogs::research_list::ResearchActionKind::Continue(follow_up) => {
                        self.app
                            .research_continue_from_menu(&action.name, follow_up.as_deref());
                    }
                    dialogs::research_list::ResearchActionKind::View => {
                        self.app.research_open_from_menu(&action.name);
                    }
                    dialogs::research_list::ResearchActionKind::ViewDeck(path) => {
                        self.app.research_open_deck_from_menu(&action.name, &path);
                    }
                    dialogs::research_list::ResearchActionKind::Manage(manage) => {
                        self.app.research_manage_from_menu(&action.name, manage);
                    }
                    dialogs::research_list::ResearchActionKind::Export(format) => {
                        self.app.research_export_from_menu(&action.name, format);
                    }
                    dialogs::research_list::ResearchActionKind::Schedule {
                        cadence,
                        notify_always,
                    } => {
                        self.app.status =
                            match self
                                .app
                                .research_schedule(&action.name, &cadence, notify_always)
                            {
                                Ok(line) | Err(line) => line,
                            };
                    }
                    dialogs::research_list::ResearchActionKind::Move(collection) => {
                        self.app
                            .research_move_from_menu(&action.name, collection.as_deref());
                    }
                    dialogs::research_list::ResearchActionKind::SaveCollection(collection) => {
                        match self.app.research_collection_save(&collection) {
                            Ok(()) => {
                                dialogs::research_list::close_collection_editor(ctx);
                                dialogs::research_list::refresh_collections(ctx, &self.app);
                            }
                            Err(e) => dialogs::research_list::collection_save_failed(ctx, &e),
                        }
                    }
                    dialogs::research_list::ResearchActionKind::DeleteCollection => {
                        match self.app.research_collection_delete(&action.name) {
                            Ok(()) => {
                                dialogs::research_list::close_collection_editor(ctx);
                                dialogs::research_list::refresh_collections(ctx, &self.app);
                            }
                            Err(e) => dialogs::research_list::collection_save_failed(ctx, &e),
                        }
                    }
                    dialogs::research_list::ResearchActionKind::Unschedule => {
                        self.app.status = match self.app.research_unschedule(&action.name) {
                            Ok(line) | Err(line) => line,
                        };
                    }
                    dialogs::research_list::ResearchActionKind::OpenFolder => {
                        let folder = self.app.cwd_path.join("research").join(&action.name);
                        self.app.open_folder(&folder);
                    }
                    dialogs::research_list::ResearchActionKind::CopyPath => {
                        let folder = self.app.cwd_path.join("research").join(&action.name);
                        ctx.copy_text(folder.display().to_string());
                    }
                }
            }
            if !dialogs::research_list::is_open(ctx) {
                self.app.close_research_list();
            }
            if let Some(pick) = dialogs::template::show(ctx, palette) {
                self.app
                    .apply_template(&pick.name, &pick.text, &pick.placeholders);
            }
            // The Memory pane's editor saves through the App, so it is drawn
            // here, where the App can be borrowed mutably: the pane that opens
            // it was drawn earlier in this frame, so the click that opened it
            // shows the dialog at once.
            dialogs::memory_edit::show(ctx, &mut self.app);
        }
        dialogs::show(ctx, &mut self.app);
        // The Cleanup pass is stepped and drawn after every other dialog, so its
        // progress and completion modals are the frontmost thing on screen while
        // folders are being removed. One modal at a time: the frame that chose
        // Delete belongs to the Cleanup dialog, the next to the pass.
        if !is_asking && !self.pump_cleanup(ctx) {
            dialogs::cleanup_progress::show(ctx, palette);
        }
        if !is_asking {
            dialogs::image_view::show(ctx, palette);
        }
    }
}
