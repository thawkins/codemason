//! The `/spec` slash command and its sub-commands, and the spec menu entries.
//!
//! A child of the slash-command dispatcher (`app/slash.rs`), moved out of that
//! file to shorten it (car Z of the 2026-12-05 audit). The dispatcher calls
//! [`App::slash_spec`]; the menu entry points stay public.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::message::Message;

use codemason_specs::SpecManager;

use crate::app::state::{App, LogLevel};

use super::parse_spec_id;

impl App {
    /// Run the `/spec` slash command.
    ///
    /// Returns `Break` where the command returns early, so the dispatcher
    /// skips its trailing UI-invariant check exactly as before.
    pub(super) async fn slash_spec(&mut self, args: &str) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        // Build the canonical `SpecManager` for the focused session's
        // directory. Single construction point for the `/spec` arms so
        // the specs root is derived in one place instead of 15
        // duplicated `current_working_dir().join("specs")` sites.
        let specs_root = self.cwd_path.join("specs");
        let spec_manager = || SpecManager::new(&specs_root);

        let cmd = SpecCommand::parse(args);
        match cmd {
            SpecCommand::Help => {
                self.append_assistant_text(SpecCommand::build_help_message());
                self.status = crate::status_text::SPEC_HELP.to_string();
            }
            SpecCommand::Create {
                specname,
                feature,
                from_research,
                folder,
            } => {
                self.spec_create(specname, feature, from_research, folder)
                    .await;
            }
            SpecCommand::Jtbd {
                spec_id,
                force,
                agent,
            } => {
                if self.spec_jtbd(spec_id, force, agent).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Validate { spec_id } => {
                self.spec_validate(&spec_manager, spec_id).await;
            }
            SpecCommand::List { args } => {
                if self.spec_list(&spec_manager, args).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Search { query } => {
                self.spec_search(&spec_manager, query).await;
            }
            SpecCommand::Status {
                spec_id,
                new_status,
            } => {
                if self
                    .spec_status(&spec_manager, spec_id, new_status)
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Task {
                spec_id,
                task_id,
                new_status,
            } => {
                if self
                    .spec_task(&spec_manager, spec_id, task_id, new_status)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Activate { spec_id } => {
                if self.spec_activate(&spec_manager, spec_id).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Deactivate => {
                if let Some(prev) = self.clear_active_spec() {
                    self.append_assistant_text(&format!(
                        "From: /spec deactivate\n\n[ok] Spec **{prev}** deactivated. \
                                 Agent prompts will no longer include spec context."
                    ));
                    self.status = crate::status_text::SPEC_DEACTIVATED.to_string();
                } else {
                    self.append_assistant_text(
                        "From: /spec deactivate\n\nNo active spec to deactivate.",
                    );
                    self.status = crate::status_text::NO_ACTIVE_SPEC.to_string();
                }
            }
            SpecCommand::Delete { spec_id, yes } => {
                if self
                    .spec_delete(&spec_manager, spec_id, yes)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Coverage { spec_id } => {
                if self.spec_coverage(&spec_manager, spec_id).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Impl {
                spec_id,
                task_id,
                dry_run,
                ignore_checklists,
                parallel,
            } => {
                if self
                    .spec_impl(
                        &spec_manager,
                        spec_id,
                        task_id,
                        dry_run,
                        ignore_checklists,
                        parallel,
                    )
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Unknown(sub)
                if sub == "create"
                    || sub == "validate"
                    || sub == "status"
                    || sub == "task"
                    || sub == "activate"
                    || sub == "coverage"
                    || sub == "impl"
                    || sub == "add"
                    || sub == "delete"
                    || sub == "jtbd"
                    || sub == "update"
                    || sub == "specify"
                    || sub == "plan"
                    || sub == "tasks"
                    || sub == "feedback"
                    || sub == "checklist"
                    || sub == "converge"
                    || sub == "clarify"
                    || sub == "analyze"
                    || sub == "govcreate"
                    || sub == "reverse" =>
            {
                // NFR-005: a missing or invalid flag must never be
                // reported by a status line alone. Each usage-error
                // subcommand states the specific cause (and its usage
                // block) in the message window, then leaves a short
                // pointer in the status line.
                match sub.as_str() {
                    "reverse" => {
                        self.append_assistant_text(&format!(
                                    "[err] **missing required argument** - no repository given \
                                     (the first argument after `/spec reverse` must be `<repo>`)\n\n{}",
                                    crate::app::reverse::reverse_help_message()
                                ));
                    }
                    "govcreate" => {
                        self.append_assistant_text(&format!(
                            "[err] **missing required argument** - `/spec govcreate` \
                                     requires `<specid> <content-ref> <target-folder>`\n\n{}",
                            SpecCommand::build_govcreate_help_message()
                        ));
                    }
                    other => {
                        self.append_assistant_text(&format!(
                            "[err] **missing required argument** - `/spec {other}` was \
                                     given incomplete arguments\n\n{}",
                            SpecCommand::build_help_message()
                        ));
                    }
                }
                self.status = crate::status_text::spec_usage(&sub);
            }
            SpecCommand::Add { spec_id, feature } => {
                self.spec_add(&spec_manager, spec_id, feature).await;
            }
            SpecCommand::Update { spec_id } => {
                if self.spec_update(&spec_manager, spec_id).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Unknown(sub) => {
                if let Some(reason) = sub.strip_prefix("reverse-usage: ") {
                    // `/spec reverse` parsed but the invocation was
                    // invalid (unknown or duplicate flag, or a `/new`
                    // scaffold-flag validation failure). `SpecCommand::
                    // parse` puts the specific cause after the prefix.
                    self.append_assistant_text(&format!(
                        "From: /spec reverse\n\n[err] **{reason}**\n\n{}",
                        crate::app::reverse::reverse_help_message()
                    ));
                    self.status = crate::status_text::SPEC_REVERSE_USAGE.to_string();
                } else {
                    self.status = crate::status_text::spec_unknown_command(&sub);
                }
            }
            SpecCommand::Specify {
                specname,
                feature,
                from_research,
            } => {
                self.spec_specify(specname, feature, from_research).await;
            }
            SpecCommand::Plan {
                spec_id,
                tech_context,
            } => {
                if self
                    .spec_plan(&spec_manager, spec_id, tech_context)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Tasks { spec_id } => {
                if self.spec_tasks(&spec_manager, spec_id).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Analyze { spec_id, deep } => {
                if self
                    .spec_analyze(&spec_manager, spec_id, deep)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Converge { spec_id } => {
                if self.spec_converge(&spec_manager, spec_id).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Checklist { spec_id, focus } => {
                if self
                    .spec_checklist(&spec_manager, spec_id, focus)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Clarify { spec_id, focus } => {
                if self
                    .spec_clarify(&spec_manager, spec_id, focus)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::Constitution { request } => {
                self.spec_constitution(request).await;
            }
            SpecCommand::Feedback { spec_id, note } => {
                if self
                    .spec_feedback(&spec_manager, spec_id, note)
                    .await
                    .is_break()
                {
                    return std::ops::ControlFlow::Break(());
                }
            }
            SpecCommand::GovCreate {
                spec_id,
                content_ref,
                target_folder,
                scaffold,
                force,
            } => {
                self.run_govcreate_orchestration(
                    spec_id,
                    content_ref,
                    target_folder,
                    scaffold,
                    force,
                );
            }
            SpecCommand::GovCreateUsage(reason) => {
                // FR-002 / FR-003: a parseable but invalid invocation
                // reports the specific cause alongside the dedicated
                // govcreate usage block (NFR-005).
                self.append_assistant_text(&format!(
                    "From: /spec govcreate\n\n[err] **{reason}**\n\n{}",
                    SpecCommand::build_govcreate_help_message()
                ));
                self.status = crate::status_text::SPEC_GOVCREATE_USAGE.to_string();
            }
            SpecCommand::Reverse {
                repo,
                create,
                depth,
                scaffold,
                folder,
            } => {
                // The validated values are handed straight to the
                // reverse handler; the scaffold request and its folder
                // are not part of the `/reverse` flag grammar, so
                // rendering them back to text would drop them.
                self.run_spec_reverse(crate::app::reverse::build_spec_reverse_args(
                    repo, create, depth, scaffold, folder,
                ));
            }
            SpecCommand::ReverseUsage(reason) => {
                // A parseable but invalid invocation reports the
                // specific cause; `reverse_help_message` already opens
                // with its own `From: /spec reverse` header.
                self.append_assistant_text(&format!(
                    "[err] **{reason}**\n\n{}",
                    crate::app::reverse::reverse_help_message()
                ));
                self.status = crate::status_text::SPEC_REVERSE_USAGE.to_string();
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Create a spec from the Spec menu's Create dialog.
    ///
    /// The same path `/spec create <name> <feature> [--from-research <name>]
    /// [--folder <path>]` takes: the generation prompt goes to the general
    /// agent and the report is written to the message window, but every option
    /// arrives as a value rather than as command text, so a requirement with
    /// quotes or a leading `--` is the requirement it names.
    ///
    /// # Arguments
    ///
    /// * `name` - the spec identifier, as the dialog validated it.
    /// * `requirement` - the feature description.
    /// * `from_research` - the research artifact to link, if any.
    /// * `folder` - the project whose `specs/` root receives the spec, if any.
    pub async fn spec_create_from_menu(
        &mut self,
        name: &str,
        requirement: &str,
        from_research: Option<String>,
        folder: Option<String>,
    ) {
        // Each menu action is a command of its own, so it opens its own
        // report block - what `execute_slash_command_inner` does for a typed
        // command - instead of continuing whatever report came before it.
        self.session.force_new_message = true;
        if self.spec_menu_refuse_while_busy("/spec create") {
            return;
        }
        self.spec_create(
            name.trim().to_string(),
            requirement.trim().to_string(),
            from_research.filter(|name| !name.trim().is_empty()),
            folder.filter(|path| !path.trim().is_empty()),
        )
        .await;
    }

    /// List the specs under the focused session's `specs/` root in the
    /// message window, as `/spec list` does (with no filters).
    pub async fn spec_list_from_menu(&mut self) {
        // A list reads no turn state, so it is safe mid-turn - but a second
        // activation must not append its table to the previous one's last
        // row, which is what `force_new_message` is for here.
        self.session.force_new_message = true;
        let specs_root = self.cwd_path.join("specs");
        let manager = move || SpecManager::new(&specs_root);
        // The table, or the argument error the dialog cannot produce, is
        // reported in the message window and the status line by the `/spec
        // list` arm itself; its ControlFlow value only matters to a dispatcher.
        // INTENTIONAL: the arm reports every outcome, so the value is dropped.
        let _ = self.spec_list(&manager, String::new()).await;
    }

    /// Implement `spec_id` from the Spec menu's Implement dialog.
    ///
    /// The same path `/spec impl <spec_id>` takes: the plan's tasks run in
    /// dependency order, one agent turn each, and the run stops on a task the
    /// agent marks blocked.
    ///
    /// # Arguments
    ///
    /// * `spec_id` - the spec the dialog picked.
    pub async fn spec_impl_from_menu(&mut self, spec_id: &str) {
        // Each menu action is a command of its own, so it opens its own
        // report block (see `spec_create_from_menu`).
        self.session.force_new_message = true;
        if self.spec_menu_refuse_while_busy("/spec impl") {
            return;
        }
        let specs_root = self.cwd_path.join("specs");
        let manager = move || SpecManager::new(&specs_root);
        // Every outcome is reported in the message window and the status line
        // by the `/spec impl` arm itself.
        // INTENTIONAL: the arm reports every outcome, so the value is dropped.
        let _ = self
            .spec_impl(
                &manager,
                spec_id.trim().to_string(),
                None,
                false,
                false,
                false,
            )
            .await;
    }

    /// Refuse a Spec menu action that would start work while a turn is
    /// executing, reporting why.
    ///
    /// The menu's backends are called directly, so they bypass
    /// [`Self::run_or_queue_slash_command`], which queues an ordinary command
    /// for the next turn boundary (FR-017/FR-005). Running one anyway would
    /// hand the session a second processor call and replace the running turn's
    /// cancellation flag, and either turn's completion could then mark the
    /// session idle - or, for `/spec impl`, advance the new run and complete a
    /// task the old one never finished. The typed command is the queued form,
    /// so it is named as the alternative.
    ///
    /// # Arguments
    ///
    /// * `action` - the command the menu entry stands for, as the report and
    ///   the status line name it.
    ///
    /// # Returns
    ///
    /// `true` when the action was refused, so the caller must not run it.
    fn spec_menu_refuse_while_busy(&mut self, action: &str) -> bool {
        if !self.is_input_blocked() {
            return false;
        }
        self.append_assistant_text(&format!(
            "From: {action}\n\n\
             [warn] The agent is still executing - nothing was started. Run it \
             again once the turn has finished, or type `{action}`, which queues \
             for the next turn boundary."
        ));
        // `append_assistant_text` clears the break it was given, so without this
        // the running turn's next delta would be appended into the refusal
        // instead of starting a message of its own.
        self.session.force_new_message = true;
        self.status = crate::status_text::spec_deferred(action);
        true
    }

    /// Parse `spec_id`, reporting it as invalid when it is not a spec ID.
    ///
    /// # Arguments
    ///
    /// * `command` - the `/spec` subcommand, as the report's `From:` line
    ///   names it (e.g. `"plan"`).
    /// * `spec_id` - the ID the user typed.
    ///
    /// # Returns
    ///
    /// The parsed ID, or `None` after the error was shown (FR-008).
    fn spec_id_or_report(
        &mut self,
        command: &str,
        spec_id: &str,
    ) -> Option<codemason_specs::spec::SpecId> {
        let id = codemason_specs::spec::SpecId::new(spec_id);
        if id.is_none() {
            self.status = crate::status_text::spec_invalid_id(spec_id);
            self.append_assistant_text(&format!(
                "From: /spec {command}\n\n**Error:** Invalid spec ID `{spec_id}`. Spec IDs \
                 must be alphanumeric with hyphens or underscores only."
            ));
        }
        id
    }

    /// Run the `/spec` `SpecCommand::Create` arm.
    async fn spec_create(
        &mut self,
        specname: String,
        feature: String,
        from_research: Option<String>,
        folder: Option<String>,
    ) {
        use codemason_specs::SpecCommand;

        let sid = self.session.session_id.clone().unwrap_or_default();
        self.append_assistant_text(&SpecCommand::build_create_message(&specname));
        self.push_log_no_agent(
            LogLevel::Info,
            SpecCommand::build_create_log(&specname, &feature),
        );

        let agent = self.select_general_agent();

        // FR-027: an explicit `--folder <path>` targets that
        // project's `specs/` root (used by `/spec reverse
        // --folder` chaining); otherwise the invoking directory
        // is used, as before.
        let templates_root = folder.as_ref().map_or_else(
            || self.cwd_path.join("specs"),
            |target| std::path::Path::new(target).join("specs"),
        );
        let overrides = template_overrides(
            &templates_root,
            &specname,
            &[
                ("spec", "SPEC.md"),
                ("plan", "PLAN.md"),
                ("testplan", "TESTPLAN.md"),
            ],
        );
        let task = match folder {
            Some(target) => format!(
                "{}{overrides}\n\nWrite the spec directory under `{target}/specs/` \
                                 (absolute path), not the current directory.",
                SpecCommand::build_create_prompt(&specname, &feature, from_research.as_deref(),)
            ),
            None => format!(
                "{}{overrides}",
                SpecCommand::build_create_prompt(&specname, &feature, from_research.as_deref())
            ),
        };
        let msg = Message::user_text(&sid, &task);
        self.session.messages.push(msg);

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = SpecCommand::build_create_status(&specname);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor.process_message(&sid, &task, &agent, flag).await {
                tracing::warn!(error = %e, "spec: generation failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid,
                    error: format!("spec generation failed: {e}"),
                });
            }
        });
    }

    /// Run the `/spec` `SpecCommand::Jtbd` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_jtbd(
        &mut self,
        spec_id: String,
        force: bool,
        agent: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        let working_dir = self.cwd_path.clone();
        let specs_root = working_dir.join("specs");

        // FR-008: validate spec ID format
        let Some(id) = self.spec_id_or_report("jtbd", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };

        let spec_dir = specs_root.join(id.as_str());
        let spec_md_path = spec_dir.join("SPEC.md");
        let jtbd_path = spec_dir.join("JTBD.md");

        let rt = tokio::runtime::Handle::current();
        let spec_id_owned = spec_id.clone();
        // Validation returns Ok(jtbd_exists) so the caller can
        // enforce the overwrite guard (FR-003 / FR-004).
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let validation: Result<bool, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                // FR-008: confirm spec directory exists
                if !spec_dir.is_dir() {
                    return Err(crate::status_text::spec_missing(&spec_id_owned, &spec_dir));
                }
                // FR-009: confirm SPEC.md exists and is readable
                match tokio::fs::read_to_string(&spec_md_path).await {
                    Ok(content) if content.trim().is_empty() => {
                        return Err(crate::status_text::spec_md_empty(&spec_md_path));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return Err(format!(
                            "SPEC.md not readable at {}: {}",
                            spec_md_path.display(),
                            e
                        ));
                    }
                }
                // FR-003/FR-004: check whether JTBD.md already exists
                let jtbd_exists = tokio::fs::metadata(&jtbd_path).await.is_ok();
                Ok(jtbd_exists)
            })
        });
        let jtbd_exists = match validation {
            Ok(exists) => exists,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec jtbd\n\n**Error:** {}", e));
                return std::ops::ControlFlow::Break(());
            }
        };

        // FR-003: refuse if JTBD.md exists and --force not given
        if jtbd_exists && !force {
            self.status = crate::status_text::spec_jtbd_exists(&spec_id);
            self.append_assistant_text(&format!(
                "From: /spec jtbd\n\n\
                                 **JTBD.md already exists** at `specs/{}/JTBD.md`.\n\
                                 Re-run with `--force` to overwrite:\n\n\
                                 `/spec jtbd {} --force`",
                spec_id, spec_id
            ));
            return std::ops::ControlFlow::Break(());
        }
        // FR-004: when --force is present the guard is bypassed
        // and the agent task below will overwrite JTBD.md.

        // FR-011: status, message, and log parity with /spec create
        let sid = self.session.session_id.clone().unwrap_or_default();
        self.append_assistant_text(&SpecCommand::build_jtbd_message(&spec_id));
        self.push_log_no_agent(
            LogLevel::Info,
            SpecCommand::build_jtbd_log(&spec_id, force, agent.as_deref()),
        );

        // FR-005: optional --agent <name> override
        let mut selected_agent = if let Some(ref agent_name) = agent {
            match self
                .cycleable_agents
                .iter()
                .find(|a| a.name == *agent_name)
                .cloned()
            {
                Some(a) => a,
                None => {
                    self.status = crate::status_text::spec_agent_not_found(agent_name);
                    self.append_assistant_text(&format!(
                        "From: /spec jtbd\n\n**Error:** Agent \
                                         `{}` not found. No task was spawned.",
                        agent_name
                    ));
                    return std::ops::ControlFlow::Break(());
                }
            }
        } else {
            // FR-002: default to general agent, fallback to current agent
            self.select_general_agent()
        };
        self.apply_selected_model_and_thinking(&mut selected_agent);

        // FR-002, FR-006, FR-007: build the JTBD analysis prompt
        let task = SpecCommand::build_jtbd_prompt(&spec_id);
        let msg = Message::user_text(&sid, &task);
        self.session.messages.push(msg);

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = SpecCommand::build_jtbd_status(&spec_id);

        let event_bus = self.event_bus.clone();
        // FR-014: clone path + spec_id for cancellation cleanup
        let jtbd_path_for_cleanup = jtbd_path.clone();
        let spec_id_for_cleanup = spec_id.clone();
        let cancel_flag_for_check = flag.clone();
        tokio::spawn(async move {
            let result = processor
                .process_message(&sid, &task, &selected_agent, flag)
                .await;

            // FR-014: if cancelled, remove partial JTBD.md and notify
            if cancel_flag_for_check.load(Ordering::Acquire) {
                // FR-013: remove any partially-written file so a
                // subsequent --force re-run starts clean.
                if jtbd_path_for_cleanup.exists() {
                    if let Err(e) = tokio::fs::remove_file(&jtbd_path_for_cleanup).await {
                        tracing::warn!(
                            error = %e,
                            "spec jtbd: failed to remove partial JTBD.md"
                        );
                    }
                }
                event_bus.publish(codemason_agent::event::Event::AgentNotice {
                    session_id: sid.clone(),
                    message: format!(
                        "spec jtbd: cancelled - partial JTBD.md for `{}` removed",
                        spec_id_for_cleanup
                    ),
                });
                return;
            }

            if let Err(e) = result {
                tracing::warn!(error = %e, "spec jtbd: analysis failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid,
                    error: format!("spec jtbd analysis failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Validate` arm.
    async fn spec_validate(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: Option<String>,
    ) {
        use codemason_specs::SddFlags;
        use codemason_specs::validate_with_constitution;

        // FR-019: Build SDD flags from loaded config so
        // SDD-specific checks are opt-in.
        let sdd_cfg = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd;
        let flags = SddFlags::from_bools(
            sdd_cfg.clarification_markers,
            sdd_cfg.quality_checklists,
            sdd_cfg.consistency_checks,
            sdd_cfg.phase_minus_one_gates,
            sdd_cfg.constitution,
            sdd_cfg.feedback_loop,
        );
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let specs = if let Some(id_str) = spec_id {
                    match codemason_specs::spec::SpecId::new(&id_str) {
                        Some(id) => match mgr.read_spec(&id).await {
                            Ok(spec) => vec![spec],
                            Err(e) => {
                                return Err(codemason_specs::manager::read_failed(&id_str, &e));
                            }
                        },
                        None => {
                            return Err(format!("spec: invalid spec ID: {}", id_str));
                        }
                    }
                } else {
                    match mgr.discover_specs().await {
                        Ok(specs) => specs,
                        Err(e) => {
                            return Err(format!("discovery failed: {}", e));
                        }
                    }
                };
                if specs.is_empty() {
                    return Ok("No specs found.".to_string());
                }
                // A missing CONSTITUTION.md loads as empty and adds no checks.
                let constitution = if flags.constitution {
                    codemason_specs::Constitution::load(mgr.root())
                        .map_err(|e| format!("failed to read CONSTITUTION.md: {e}"))?
                } else {
                    codemason_specs::Constitution::empty()
                };
                let mut lines = vec!["From: /spec validate".to_string()];
                for spec in &specs {
                    let report = validate_with_constitution(spec, &flags, &constitution);
                    lines.push(format!("\n## Validation: `{}`", spec.id));
                    lines.push(report.format(spec.id.as_str()));
                }
                Ok(lines.join("\n"))
            })
        });
        match result {
            Ok(output) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::SPEC_VALIDATION_COMPLETE.to_string();
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec validate\n\n**Error:** {}", e));
            }
        }
    }

    /// Run the `/spec` `SpecCommand::List` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_list(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        args: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecFilter;
        use codemason_specs::spec::SpecStatus;

        let mgr = spec_manager();
        let mut filter = SpecFilter::new();
        // Accept both the documented `--status <s>` form and
        // `--status=<s>`; reject anything unrecognised rather
        // than silently listing every spec.
        const USAGE: &str = "Usage: /spec list [--status <status>] \
                                             [--prefix <prefix>] [--archived]";
        let mut arg_error: Option<String> = None;
        let mut tokens = args.split_whitespace().peekable();
        while let Some(token) = tokens.next() {
            let (flag, inline) = match token.split_once('=') {
                Some((f, v)) => (f, Some(v)),
                None => (token, None),
            };
            match flag {
                "--archived" if inline.is_none() => {
                    filter = filter.with_archived();
                }
                "--status" | "--prefix" => {
                    // A following option (`--archived`) is not a value:
                    // leave it to be parsed as its own flag.
                    let Some(val) = inline
                        .or_else(|| tokens.next_if(|t| !t.starts_with("--")))
                        .filter(|v| !v.is_empty())
                    else {
                        arg_error = Some(format!(
                            "{}. {USAGE}",
                            crate::status_text::spec_flag_needs_value(flag)
                        ));
                        break;
                    };
                    if flag == "--prefix" {
                        filter = filter.with_id_prefix(val);
                    } else if let Some(status) = SpecStatus::parse(val) {
                        filter = filter.with_status(status);
                        // Listing archived specs by status must
                        // not be hidden by the default filter.
                        if status == SpecStatus::Archived {
                            filter = filter.with_archived();
                        }
                    } else {
                        let valid = SpecStatus::ALL
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        arg_error = Some(format!(
                            "{}. Valid: {valid}",
                            codemason_specs::manager::unknown_status(val)
                        ));
                        break;
                    }
                }
                _ => {
                    arg_error = Some(format!(
                        "{}. {USAGE}",
                        crate::status_text::spec_unknown_argument(token)
                    ));
                    break;
                }
            }
        }
        if let Some(e) = arg_error {
            self.append_assistant_text(&format!("From: /spec list\n\n**Error:** {e}"));
            self.status = crate::status_text::spec_failed(&e);
            return std::ops::ControlFlow::Break(());
        }
        let rt = tokio::runtime::Handle::current();
        let result: Result<(usize, String), String> =
                            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                            tokio::task::block_in_place(|| {
                                rt.block_on(async {
                                    let specs = match mgr.list_specs(&filter).await {
                                        Ok(s) => s,
                                        Err(e) => return Err(format!("list failed: {}", e)),
                                    };
                                    let count = specs.len();
                                    if specs.is_empty() {
                                        return Ok((
                                            0,
                                            "From: /spec list\n\nNo specs found.".to_string(),
                                        ));
                                    }
                                    let mut lines =
                                        vec!["From: /spec list".to_string(), String::new()];
                                    // A Markdown table draws its own header
                                    // rule, so the cells need no padding and the
                                    // title is not cut: a reader gets the whole
                                    // value, and `mdtable` escapes the pipes a
                                    // title may carry.
                                    lines.push(
                                        codemason_types::mdtable::table(
                                            &["ID", "Status", "Title"],
                                            specs.iter().map(|spec| {
                                                vec![
                                                    spec.id.as_str().to_string(),
                                                    spec.status.as_str().to_string(),
                                                    spec.title.clone(),
                                                ]
                                            }),
                                        )
                                        .trim_end()
                                        .to_string(),
                                    );
                                    Ok((count, lines.join("\n")))
                                })
                            });
        match result {
            Ok((count, output)) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::specs_listed(count);
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Search` arm.
    async fn spec_search(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        query: String,
    ) {
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let results = match mgr.search_specs(&query).await {
                    Ok(r) => r,
                    Err(e) => return Err(format!("search failed: {}", e)),
                };
                if results.is_empty() {
                    return Ok(format!("No specs found matching '{}'.", query));
                }
                let mut lines = vec![format!("From: /spec search '{}'", query), String::new()];
                for r in &results {
                    lines.push(format!(
                        "## {} (score: {}, status: {})",
                        r.spec.id, r.score, r.spec.status
                    ));
                    lines.push(format!("**{}**", r.spec.title));
                    for snippet in &r.snippets {
                        lines.push(format!("- {}", snippet));
                    }
                    lines.push(String::new());
                }
                Ok(lines.join("\n"))
            })
        });
        match result {
            Ok(output) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::SPEC_SEARCH_COMPLETE.to_string();
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
            }
        }
    }

    /// Run the `/spec` `SpecCommand::Status` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    fn spec_status(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        new_status: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SddFlags;

        let mgr = spec_manager();
        let Some(id) = parse_spec_id(&spec_id) else {
            self.report_invalid_spec_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };
        let rt = tokio::runtime::Handle::current();
        // FR-019: gate the SDD checks via config flags.
        let sdd_cfg = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd;
        let flags = SddFlags::from_bools(
            sdd_cfg.clarification_markers,
            sdd_cfg.quality_checklists,
            sdd_cfg.consistency_checks,
            sdd_cfg.phase_minus_one_gates,
            sdd_cfg.constitution,
            sdd_cfg.feedback_loop,
        );
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(mgr.status_command(id.as_str(), new_status.as_deref(), "user", &flags))
        })
        .map(|outcome| match outcome {
            codemason_specs::StatusOutcome::Transitioned { id, from, to } => {
                let mut text = format!(
                    "From: /spec status\n\n**{}** transitioned from `{}` to `{}`.",
                    id,
                    from.as_str(),
                    to.as_str()
                );
                // Verifying a spec the code was never checked against is
                // allowed, but not silently.
                if to == codemason_specs::spec::SpecStatus::Verified {
                    let log_path = mgr
                        .root()
                        .join(id.as_str())
                        .join(codemason_specs::converge::CONVERGENCE_FILE);
                    // A missing log is the "never checked" case the warning names.
                    let log = std::fs::read_to_string(log_path).ok(); // no-error-ok: absent log means never converged
                    if let Some(warning) =
                        codemason_specs::converge::verify_warning(id.as_str(), log.as_deref())
                    {
                        text.push_str("\n\n");
                        text.push_str(&warning);
                    }
                }
                text
            }
            codemason_specs::StatusOutcome::Current {
                id,
                status,
                allowed,
            } => format!(
                "From: /spec status\n\n**{}** - current status: `{}`\n\
                                 Allowed transitions: {}",
                id,
                status.as_str(),
                allowed
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
        match result {
            Ok(output) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::SPEC_STATUS_UPDATED.to_string();
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec status\n\n**Error:** {}", e));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Task` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_task(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        task_id: Option<String>,
        new_status: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        let mgr = spec_manager();
        let Some(id) = parse_spec_id(&spec_id) else {
            self.report_invalid_spec_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let mut spec = match mgr.read_spec(&id).await {
                    Ok(s) => s,
                    Err(e) => {
                        return Err(codemason_specs::manager::read_failed(&spec_id, &e));
                    }
                };
                if let Some(task_id_str) = task_id {
                    if let Some(new_status_str) = new_status {
                        use codemason_specs::spec::TaskStatus;
                        let Some(new_status) = TaskStatus::parse(&new_status_str) else {
                            return Err(crate::status_text::spec_unknown_task_status(
                                &new_status_str,
                            ));
                        };
                        mgr.update_task_status(&mut spec, &task_id_str, new_status)
                            .await
                            .map_err(|e| format!("task update failed: {e}"))?;
                        Ok(format!(
                            "From: /spec task\n\n\
                                **{}** task `{}` updated to `{}`.",
                            spec.id,
                            task_id_str,
                            new_status.as_str()
                        ))
                    } else {
                        // Show specific task
                        let task = spec.tasks.iter().find(|t| t.id == task_id_str);
                        match task {
                            Some(t) => {
                                let mut lines = vec![
                                    format!("From: /spec task\n\n## Task {} - {}", t.id, t.title),
                                    format!("- **Status:** {}", t.status.as_str()),
                                    format!("- **Effort:** {}", t.effort),
                                    format!("- **Priority:** {}", t.priority),
                                ];
                                if !t.linked_requirements.is_empty() {
                                    lines.push(format!(
                                        "- **Requirements:** {}",
                                        t.linked_requirements.join(", ")
                                    ));
                                }
                                if !t.dependencies.is_empty() {
                                    lines.push(format!(
                                        "- **Dependencies:** {}",
                                        t.dependencies.join(", ")
                                    ));
                                }
                                // Stored as UTC epoch seconds; shown
                                // in the user's local time zone.
                                let completed = t
                                    .completed_at
                                    .and_then(|s| i64::try_from(s).ok())
                                    .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                                    .map(|dt| {
                                        dt.with_timezone(&chrono::Local)
                                            .format("%Y-%m-%d %H:%M %Z")
                                            .to_string()
                                    });
                                if let Some(when) = completed {
                                    lines.push(format!("- **Completed:** {when}"));
                                }
                                Ok(lines.join("\n"))
                            }
                            None => Err(crate::status_text::spec_task_not_found(
                                &task_id_str,
                                spec.id.as_str(),
                            )),
                        }
                    }
                } else {
                    // List all tasks
                    let mut lines =
                        vec![format!("From: /spec task\n\n## Tasks for **{}**", spec.id)];
                    if spec.tasks.is_empty() {
                        lines.push("No tasks found.".to_string());
                    } else {
                        lines.extend(
                            [
                                "| ID | Title | Status | Effort | Priority |",
                                "|----|-------|--------|--------|----------|",
                            ]
                            .map(String::from),
                        );
                        for t in &spec.tasks {
                            lines.push(format!(
                                "| {} | {} | {} | {} | {} |",
                                t.id,
                                t.title,
                                t.status.as_str(),
                                t.effort,
                                t.priority
                            ));
                        }
                    }
                    Ok(lines.join("\n"))
                }
            })
        });
        match result {
            Ok(output) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::SPEC_TASK_COMPLETE.to_string();
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec task\n\n**Error:** {}", e));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Activate` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_activate(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
    ) -> std::ops::ControlFlow<()> {
        let mgr = spec_manager();
        let Some(id) = parse_spec_id(&spec_id) else {
            self.report_invalid_spec_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<_, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                match mgr.read_spec(&id).await {
                    Ok(spec) => Ok(spec),
                    Err(e) => Err(codemason_specs::manager::read_failed(&spec_id, &e)),
                }
            })
        });
        match result {
            Ok(spec) => {
                self.session.active_spec = Some(spec_id.clone());
                self.spec_manager = Some(Arc::new(mgr));
                // Also set on the session processor so auto-updates work.
                // Wrap the nested `block_on` in `block_in_place` so it
                // releases the current worker instead of deadlocking on
                // the UI runtime (FUNC-015).
                // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                let _ = tokio::task::block_in_place(|| {
                    // INTENTIONAL: bridge to the async spec manager; the value is the spec id, not an error
                    rt.block_on(async {
                        self.session_processor
                            .active_spec
                            .write()
                            .await
                            .replace(spec_id.clone())
                    })
                });
                let _ = self // INTENTIONAL: in-memory state is authoritative
                    .session_processor
                    .spec_manager
                    // Reuse the manager Arc built above instead of
                    // constructing a second SpecManager for the same
                    // specs_root.
                    .set(
                        self.spec_manager
                            .clone()
                            .unwrap_or_else(|| Arc::new(spec_manager())),
                    );
                self.append_assistant_text(&format!(
                    "From: /spec activate\n\n\
                                     [ok] **{}** is now the active spec.\n\n\
                                     Status: {}\n\
                                     Title: {}\n\
                                     Requirements: {}\n\
                                     Tasks: {}\n\n\
                                     This spec's requirements and tasks will be injected into the \
                                     agent's system prompt.",
                    spec.id,
                    spec.status.as_str(),
                    spec.title,
                    spec.requirements.len(),
                    spec.tasks.len()
                ));
                self.status = crate::status_text::spec_activated(&spec_id);
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec activate\n\n**Error:** {}", e));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Delete` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_delete(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        yes: bool,
    ) -> std::ops::ControlFlow<()> {
        let mgr = spec_manager();
        let Some(id) = parse_spec_id(&spec_id) else {
            self.report_invalid_spec_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };
        if !yes {
            self.append_assistant_text(&format!(
                "From: /spec delete\n\nRefusing to delete specs/{spec_id} without \
                                 confirmation. Run `/spec delete {spec_id} --yes` to confirm."
            ));
            return std::ops::ControlFlow::Break(());
        }
        let rt = tokio::runtime::Handle::current();
        // Run inline (not spawned) so the active spec can be
        // cleared only after the directory is really gone.
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result =
            tokio::task::block_in_place(|| rt.block_on(async { mgr.delete_spec(&id).await }));
        match result {
            Ok(()) => {
                // A deleted spec must not stay injected into
                // the agent's system prompt.
                let was_active = self.session.active_spec.as_deref() == Some(&spec_id);
                if was_active {
                    self.clear_active_spec();
                }
                let note = if was_active {
                    " It was the active spec and has been deactivated."
                } else {
                    ""
                };
                self.append_assistant_text(&format!(
                    "From: /spec delete\n\n[ok] Deleted specs/{spec_id}.{note}"
                ));
                self.status = crate::status_text::spec_deleted(&spec_id);
            }
            Err(e) => {
                self.append_assistant_text(&format!("From: /spec delete\n\n**Error:** {e}"));
                self.status = format!("spec: delete failed: {e}");
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Coverage` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_coverage(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
    ) -> std::ops::ControlFlow<()> {
        let mgr = spec_manager();
        let Some(id) = parse_spec_id(&spec_id) else {
            self.report_invalid_spec_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let spec = match mgr.read_spec(&id).await {
                    Ok(s) => s,
                    Err(e) => {
                        return Err(codemason_specs::manager::read_failed(&spec_id, &e));
                    }
                };
                // Rendering lives in `Spec::coverage_report`
                // (codemason-specs) so this arm and the
                // `spec_coverage` agent tool always agree on
                // format and status symbols.
                Ok(format!(
                    "From: /spec coverage\n\n{}",
                    spec.coverage_report()
                ))
            })
        });
        match result {
            Ok(output) => {
                self.append_assistant_text(&output);
                self.status = crate::status_text::SPEC_COVERAGE_COMPLETE.to_string();
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec coverage\n\n**Error:** {}", e));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Impl` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_impl(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        task_id: Option<String>,
        dry_run: bool,
        ignore_checklists: bool,
        parallel: bool,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SddFlags;

        use codemason_specs::{ImplOptions, SpecImplRunner};
        let working_dir = self.cwd_path.clone();
        let specs_root = working_dir.join("specs");

        // Validate spec exists
        let Some(sid) = codemason_specs::spec::SpecId::new(&spec_id) else {
            self.status = crate::status_text::spec_invalid_id(&spec_id);
            return std::ops::ControlFlow::Break(());
        };

        // Check spec exists on disk and read its status
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let read_spec: Option<codemason_specs::Spec> =
            tokio::task::block_in_place(|| rt.block_on(async { mgr.read_spec(&sid).await.ok() }));
        let spec_exists = read_spec.is_some();
        let spec_status = read_spec.as_ref().map(|s| s.status);
        if !spec_exists {
            // List available specs with plans
            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
            let available: Vec<String> = tokio::task::block_in_place(|| {
                rt.block_on(async {
                    match mgr.discover_specs().await {
                        Ok(specs) => specs
                            .iter()
                            .map(|s| format!("  - {} ({})", s.id, s.status.as_str()))
                            .collect(),
                        Err(_) => vec![],
                    }
                })
            });
            let avail_str = if available.is_empty() {
                "  (none found)".to_string()
            } else {
                available.join("\n")
            };
            self.append_assistant_text(&format!(
                "From: /spec impl\n\n**Error:** Spec `{}` not found.\n\n\
                                 Available specs:\n{}",
                spec_id, avail_str
            ));
            self.status = crate::status_text::spec_not_found(&spec_id);
            return std::ops::ControlFlow::Break(());
        }

        // Check if already implemented (FR-026)
        if let Some(status) = spec_status {
            if matches!(
                status,
                codemason_specs::spec::SpecStatus::Implemented
                    | codemason_specs::spec::SpecStatus::Verified
            ) {
                // Only `implemented` can reopen; a verified spec
                // is closed and must be archived and re-drafted.
                let hint = if status == codemason_specs::spec::SpecStatus::Implemented {
                    format!(
                        "To re-implement, reopen it first: \
                                         `/spec status {spec_id} in_progress`"
                    )
                } else {
                    "A verified spec cannot be reopened; archive it and start \
                                     again from `draft`."
                        .to_string()
                };
                self.append_assistant_text(&format!(
                    "From: /spec impl\n\n[warn] Spec **{spec_id}** is already \
                                     marked as **{}**.\n\n{hint}",
                    status.as_str()
                ));
                self.status = crate::status_text::spec_already(&spec_id, status.as_str());
                return std::ops::ControlFlow::Break(());
            }
        }

        // Build options
        let mut opts = ImplOptions::new();
        if let Some(ref tid) = task_id {
            opts = opts.with_task(tid);
        }
        if dry_run {
            opts = opts.with_dry_run();
        }
        if parallel {
            opts = opts.with_parallel();
        }
        // FR-019: gate the in_progress transition checks with
        // the configured SDD flags, as `/spec status` does.
        let sdd_cfg = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd;
        opts = opts.with_sdd_flags(SddFlags::from_bools(
            sdd_cfg.clarification_markers,
            sdd_cfg.quality_checklists,
            sdd_cfg.consistency_checks,
            sdd_cfg.phase_minus_one_gates,
            sdd_cfg.constitution,
            sdd_cfg.feedback_loop,
        ));

        // Warn (never block) when the artifacts contradict each other or the
        // constitution: the user may know better, but should not start an
        // implementation run without seeing it.
        if let Some(spec) = &read_spec {
            match self.spec_analysis(spec) {
                Ok(findings) => {
                    let critical = findings
                        .iter()
                        .filter(|f| f.severity == codemason_specs::FindingSeverity::Critical)
                        .count();
                    if critical > 0 {
                        self.append_assistant_text(&format!(
                            "From: /spec impl\n\n[warn] `{spec_id}` has {critical} critical \
                             analysis finding(s); run `/spec analyze {spec_id}` to see them. \
                             This does not stop the run.\n\n"
                        ));
                    }
                }
                Err(e) => self.push_log_no_agent(
                    crate::app::LogLevel::Warn,
                    format!("spec impl: analysis skipped: {e}"),
                ),
            }
        }

        // Requirement-quality checklists gate the run: only the user ticks
        // items, so an unticked one means the requirements are not signed off.
        if let Some(spec) = &read_spec {
            let spec_dir = mgr.root().join(&spec_id);
            let seed = sdd_cfg.quality_checklists && !dry_run;
            match spec_checklist_items(&spec_dir, &spec.title, seed) {
                Ok(items) if items.is_empty() => {}
                Ok(items) if dry_run || ignore_checklists => {
                    let why = if dry_run {
                        "a real run will wait for them"
                    } else {
                        "starting anyway (--ignore-checklists)"
                    };
                    self.append_assistant_text(&format!(
                        "From: /spec impl\n\n[warn] `{spec_id}` has {} unticked checklist \
                         item(s) in `specs/{spec_id}/checklists/`; {why}.\n\n",
                        items.len()
                    ));
                }
                Ok(items) => {
                    self.append_assistant_text(&format!(
                        "From: /spec impl\n\n{}",
                        codemason_specs::checklist::format_blocking_items(&spec_id, &items)
                    ));
                    self.status =
                        crate::status_text::spec_waits_for_checklists(&spec_id, items.len());
                    return std::ops::ControlFlow::Break(());
                }
                Err(e) => {
                    self.append_assistant_text(&format!(
                        "From: /spec impl\n\n**Error:** cannot read \
                         `specs/{spec_id}/checklists/`: {e}"
                    ));
                    self.status = format!("spec: {spec_id} checklists unreadable");
                    return std::ops::ControlFlow::Break(());
                }
            }
        }

        // Create runner
        let runner_result: Result<SpecImplRunner, String> =
                            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                            tokio::task::block_in_place(|| {
                                rt.block_on(async {
                                    match SpecImplRunner::new(&spec_id, specs_root.clone(), opts)
                                        .await
                                    {
                                        Ok(r) => Ok(r),
                                        Err(e) => Err(format!("spec impl failed: {}", e)),
                                    }
                                })
                            });

        match runner_result {
            Ok(runner) => {
                let is_dry_run = dry_run;
                // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                let result: Result<_, String> = tokio::task::block_in_place(|| {
                    rt.block_on(async {
                        match runner.run().await {
                            Ok(r) => Ok(r),
                            Err(e) => Err(format!("spec impl failed: {e}")),
                        }
                    })
                });
                match result {
                    Ok(impl_result) => {
                        // Display summary
                        self.append_assistant_text(&impl_result.summary);

                        if is_dry_run || impl_result.total_tasks == 0 {
                            self.status = crate::status_text::spec_dry_run_complete(&spec_id);
                        } else {
                            // Drive tasks ONE AT A TIME. The previous
                            // implementation injected the entire compound
                            // prompt in a single `process_message` call,
                            // which meant the agent would often stop after
                            // the first task (considering its immediate goal
                            // satisfied) and never reach the remaining
                            // tasks. Instead, we store the execution order
                            // and dispatch the first task's prompt now; the
                            // `Event::MessageEnd` handler advances to the
                            // next task once the agent marks the current
                            // one `completed`.
                            let task_ids: Vec<String> = runner
                                .execution_order()
                                .iter()
                                .map(|&i| runner.tasks()[i].id.clone())
                                .collect();
                            let total = task_ids.len();

                            // The session task tracker is populated
                            // lazily by `spec_task_update` calls from
                            // the agent (creates-or-updates), not by
                            // pre-created milestone rows here.
                            //
                            // A new run replaces the record of the last
                            // one, and its progress card is anchored to
                            // the summary just written, so it is drawn
                            // where the run was asked for.
                            self.session.spec_settled = None;
                            self.session.spec_anchor =
                                self.session.messages.last().map(|m| m.id.clone());
                            self.session.spec_impl_state = Some(crate::app::state::SpecImplState {
                                spec_id: spec_id.clone(),
                                specs_root: specs_root.clone(),
                                task_ids,
                                current_rank: 1,
                                total,
                                runner: runner.clone(),
                            });

                            // Dispatch the first task's prompt.
                            if let Some(prompt) = runner.task_prompt(1) {
                                let last = runner.group_len(1).max(1);
                                self.dispatch_spec_impl_task(prompt, &spec_id, 1, last, total);
                            }
                        }
                    }
                    Err(e) => {
                        self.append_assistant_text(&format!(
                            "From: /spec impl\n\n**Error:** {}",
                            e
                        ));
                        self.status = crate::status_text::spec_failed(&e);
                    }
                }
            }
            Err(e) => {
                self.append_assistant_text(&format!("From: /spec impl\n\n**Error:** {}", e));
                self.status = crate::status_text::spec_failed(&e);
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Add` arm.
    async fn spec_add(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        feature: String,
    ) {
        use codemason_specs::SpecCommand;

        self.append_assistant_text(&SpecCommand::build_add_message(&spec_id, &feature));
        self.push_log_no_agent(
            crate::app::LogLevel::Info,
            SpecCommand::build_add_log(&spec_id, &feature),
        );

        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();

        // Load existing spec to get content and next IDs
        let spec_id_owned = spec_id.clone();
        let feature_owned = feature.clone();
        let result: Result<(String, u32, u32, u32), String> =
                            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                            tokio::task::block_in_place(|| {
                                rt.block_on(async {
                                    use codemason_specs::id_scanner;
                                    let sid = match codemason_specs::spec::SpecId::new(&spec_id_owned)
                                    {
                                        Some(id) => id,
                                        None => {
                                            return Err(format!(
                                                "spec: invalid spec ID: {}",
                                                spec_id_owned
                                            ));
                                        }
                                    };
                                    let spec = match mgr.read_spec(&sid).await {
                                        Ok(s) => s,
                                        Err(e) => {
                                            return Err(format!(
                                                "spec: failed to read {}: {}",
                                                spec_id_owned, e
                                            ));
                                        }
                                    };
                                    if spec.status == codemason_specs::spec::SpecStatus::Archived {
                                        return Err(format!(
                                            "spec: '{}' is archived and cannot be modified",
                                            spec_id_owned
                                        ));
                                    }
                                    let next_fr = id_scanner::highest_fr(&spec.spec_md) + 1;
                                    let next_nfr = id_scanner::highest_nfr(&spec.spec_md) + 1;
                                    let next_task = id_scanner::highest_task(&spec.plan_md) + 1;
                                    let prompt = SpecCommand::build_add_prompt(
                                        &spec_id_owned,
                                        &feature_owned,
                                        &spec.spec_md,
                                        &spec.plan_md,
                                        next_fr,
                                        next_nfr,
                                        next_task,
                                    );
                                    Ok((prompt, next_fr, next_nfr, next_task))
                                })
                            });

        match result {
            Ok((prompt, _next_fr, _next_nfr, _next_task)) => {
                let sid = self.session.session_id.clone().unwrap_or_default();
                // Select general agent (not explore - add requires
                // editing SPEC.md and PLAN.md, and explore's prompt
                // says "Do NOT modify any files").
                let agent = self.select_general_agent();

                let msg = Message::user_text(&sid, &prompt);
                self.session.messages.push(msg);

                let processor = self.session_processor.clone();
                let flag = Arc::new(AtomicBool::new(false));
                self.session.cancel_flag = Some(flag.clone());
                self.session.is_processing = true;
                self.status = SpecCommand::build_add_status(&spec_id);

                let event_bus = self.event_bus.clone();
                let specs_root_phase2 = self.cwd_path.clone().join("specs");
                let spec_id_phase2 = spec_id.clone();
                tokio::spawn(async move {
                    // Phase 1: incremental add - the LLM uses the
                    // `read` and `Edit` tools directly to insert new
                    // requirements into SPEC.md and new task rows
                    // into PLAN.md. No post-processing needed.
                    let phase1_result =
                        processor.process_message(&sid, &prompt, &agent, flag).await;
                    if let Err(e) = phase1_result {
                        tracing::warn!(error = %e, "spec: add generation failed");
                        event_bus.publish(codemason_agent::event::Event::AgentError {
                            session_id: sid,
                            error: format!("spec add generation failed: {e}"),
                        });
                        return;
                    }

                    // Phase 2: regenerate PLAN.md + TESTPLAN.md
                    // (same as /spec update - re-read the updated
                    // SPEC.md and fully regenerate both files)
                    let sid2 = match codemason_specs::spec::SpecId::new(&spec_id_phase2) {
                        Some(id) => id,
                        None => {
                            tracing::warn!(
                                "spec: invalid spec ID after add phase: {}",
                                spec_id_phase2
                            );
                            return;
                        }
                    };
                    let mgr2 = SpecManager::new(&specs_root_phase2);
                    let plan_md = match mgr2.read_spec(&sid2).await {
                        Ok(spec) => spec.plan_md,
                        Err(e) => {
                            tracing::warn!(
                                error = %e,
                                "spec: failed to read spec after add phase"
                            );
                            return;
                        }
                    };

                    let update_prompt = SpecCommand::build_update_prompt(&spec_id_phase2, &plan_md);
                    let flag2 = Arc::new(AtomicBool::new(false));
                    if let Err(e) = processor
                        .process_message(&sid, &update_prompt, &agent, flag2)
                        .await
                    {
                        tracing::warn!(
                            error = %e,
                            "spec: update generation failed after add"
                        );
                        event_bus.publish(codemason_agent::event::Event::AgentError {
                            session_id: sid,
                            error: format!("spec update generation failed after add: {e}"),
                        });
                    }
                });
            }
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec add\n\n**Error:** {}", e));
            }
        }
    }

    /// Run the `/spec` `SpecCommand::Update` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_update(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        // FR-006: validate spec ID format
        let Some(sid) = self.spec_id_or_report("update", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };

        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();

        // FR-005/FR-010: read spec, guard archived, read PLAN.md
        let spec_id_owned = spec_id.clone();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let spec = match mgr.read_spec(&sid).await {
                    Ok(s) => s,
                    Err(_e) => {
                        // List available specs on not-found
                        return Err(spec_not_found(&mgr, &spec_id_owned).await);
                    }
                };
                // FR-013: guard archived specs
                if spec.status == codemason_specs::spec::SpecStatus::Archived {
                    return Err(format!(
                        "spec: '{}' is archived and cannot be updated",
                        spec_id_owned
                    ));
                }
                // FR-011: read existing PLAN.md for status preservation
                Ok(spec.plan_md)
            })
        });

        let plan_md = match result {
            Ok(p) => p,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec update\n\n**Error:** {}", e));
                return std::ops::ControlFlow::Break(());
            }
        };

        // FR-009: status, message, and log
        self.append_assistant_text(&SpecCommand::build_update_message(&spec_id));
        self.push_log_no_agent(
            crate::app::LogLevel::Info,
            SpecCommand::build_update_log(&spec_id),
        );

        // Select general agent (not explore - update requires
        // writing files, and explore's prompt says "Do NOT
        // modify any files").
        let agent = self.select_general_agent();

        // FR-008/FR-011: build prompt with plan_md for status preservation
        let mut prompt = SpecCommand::build_update_prompt(&spec_id, &plan_md);
        prompt.push_str(&template_overrides(
            &self.cwd_path.join("specs"),
            &spec_id,
            &[("plan", "PLAN.md"), ("testplan", "TESTPLAN.md")],
        ));
        let sid = self.session.session_id.clone().unwrap_or_default();
        let msg = Message::user_text(&sid, &prompt);
        self.session.messages.push(msg);

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = SpecCommand::build_update_status(&spec_id);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor.process_message(&sid, &prompt, &agent, flag).await {
                tracing::warn!(error = %e, "spec: update generation failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid,
                    error: format!("spec update generation failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Specify` arm.
    async fn spec_specify(
        &mut self,
        specname: String,
        feature: String,
        from_research: Option<String>,
    ) {
        use codemason_specs::SpecCommand;

        let sid = self.session.session_id.clone().unwrap_or_default();
        self.append_assistant_text(&SpecCommand::build_specify_message(&specname));
        self.push_log_no_agent(
            LogLevel::Info,
            SpecCommand::build_specify_log(&specname, &feature),
        );

        // FR-009: optionally create a git branch for the spec.
        let sdd_cfg = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd;
        if sdd_cfg.branch_per_spec {
            let working_dir = self.cwd_path.clone();
            let branch_result = codemason_specs::create_spec_branch(&specname, &working_dir);
            self.append_assistant_text(&SpecCommand::build_branch_message(&branch_result));
            self.push_log_no_agent(
                LogLevel::Info,
                SpecCommand::build_branch_log(&specname, &branch_result),
            );
        }

        let agent = self.select_general_agent();

        let mut task =
            SpecCommand::build_specify_prompt(&specname, &feature, from_research.as_deref());
        task.push_str(&template_overrides(
            &self.cwd_path.join("specs"),
            &specname,
            &[("spec", "SPEC.md")],
        ));
        let msg = Message::user_text(&sid, &task);
        self.session.messages.push(msg);

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = SpecCommand::build_specify_status(&specname);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor.process_message(&sid, &task, &agent, flag).await {
                tracing::warn!(error = %e, "spec: specify generation failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid,
                    error: format!("spec specify generation failed: {e}"),
                });
            }
        });
    }

    /// Run the `/spec` `SpecCommand::Plan` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_plan(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        tech_context: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        // FR-006: validate spec ID format
        let Some(sid) = self.spec_id_or_report("plan", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };

        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();

        // Read SPEC.md (and existing PLAN.md for status preservation)
        let spec_id_owned = spec_id.clone();
        let result: Result<(String, String, String), String> =
                            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                            tokio::task::block_in_place(|| {
                                rt.block_on(async {
                                    let spec = match mgr.read_spec(&sid).await {
                                        Ok(s) => s,
                                        Err(_e) => {
                                            return Err(spec_not_found(&mgr, &spec_id_owned).await);
                                        }
                                    };
                                    if spec.status == codemason_specs::spec::SpecStatus::Archived {
                                        return Err(format!(
                                            "spec: '{}' is archived and cannot be updated",
                                            spec_id_owned
                                        ));
                                    }
                                    Ok((spec.spec_md, spec.plan_md, spec.feedback_md.clone()))
                                })
                            });

        let (spec_md, plan_md, feedback_md) = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec plan\n\n**Error:** {}", e));
                return std::ops::ControlFlow::Break(());
            }
        };

        // FR-011/FR-012/FR-017: check whether data-model,
        // contracts, and feedback surfacing are enabled
        let sdd_cfg = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd;
        let data_model_enabled = sdd_cfg.data_model;
        let contracts_enabled = sdd_cfg.contracts;
        let feedback_enabled = sdd_cfg.feedback_loop;
        // FR-017: load FEEDBACK.md content when feedback loop is
        // enabled, so it can be surfaced during plan regeneration
        let feedback_md = if feedback_enabled {
            feedback_md.as_str()
        } else {
            ""
        };

        self.append_assistant_text(&SpecCommand::build_plan_message(
            &spec_id,
            &tech_context,
            data_model_enabled,
            contracts_enabled,
            feedback_enabled,
        ));
        self.push_log_no_agent(
            crate::app::LogLevel::Info,
            SpecCommand::build_plan_log(&spec_id, &tech_context),
        );

        let agent = self.select_general_agent();

        let mut prompt = SpecCommand::build_plan_prompt(
            &spec_id,
            &tech_context,
            &spec_md,
            &plan_md,
            data_model_enabled,
            contracts_enabled,
            feedback_md,
        );
        prompt.push_str(&template_overrides(
            &self.cwd_path.join("specs"),
            &spec_id,
            &[("plan", "PLAN.md")],
        ));
        // The constitution binds the plan through its Phase -1 gates, which
        // `/spec validate` then checks against the same articles.
        if sdd_cfg.constitution {
            match codemason_specs::Constitution::load(&self.cwd_path.join("specs")) {
                Ok(constitution) => {
                    prompt.push_str(&SpecCommand::build_constitution_instruction(&constitution));
                }
                Err(e) => {
                    self.push_log_no_agent(
                        crate::app::LogLevel::Warn,
                        format!("spec plan: CONSTITUTION.md not read, plan is unconstrained: {e}"),
                    );
                }
            }
        }
        let sid_msg = self.session.session_id.clone().unwrap_or_default();
        let msg = Message::user_text(&sid_msg, &prompt);
        self.session.messages.push(msg);

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = SpecCommand::build_plan_status(&spec_id);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor
                .process_message(&sid_msg, &prompt, &agent, flag)
                .await
            {
                tracing::warn!(error = %e, "spec: plan generation failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid_msg,
                    error: format!("spec plan generation failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Tasks` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_tasks(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        let working_dir = self.cwd_path.clone();
        let specs_root = working_dir.join("specs");

        // FR-006: validate spec ID format
        let Some(sid) = self.spec_id_or_report("tasks", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };

        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();

        // Read spec to get plan_md and title
        let spec_id_owned = spec_id.clone();
        let result: Result<
            (String, String, String, codemason_specs::spec::SpecStatus),
            String,
            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        > = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let spec = match mgr.read_spec(&sid).await {
                    Ok(s) => s,
                    Err(_e) => {
                        return Err(spec_not_found(&mgr, &spec_id_owned).await);
                    }
                };
                if spec.status == codemason_specs::spec::SpecStatus::Archived {
                    return Err(format!(
                        "spec: '{}' is archived and cannot be updated",
                        spec_id_owned
                    ));
                }
                Ok((spec.spec_md, spec.plan_md, spec.title, spec.status))
            })
        });

        let (spec_md, plan_md, title, _status) = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec tasks\n\n**Error:** {}", e));
                return std::ops::ControlFlow::Break(());
            }
        };

        // Check PLAN.md is not empty
        if plan_md.trim().is_empty() {
            self.status = crate::status_text::spec_plan_empty(&spec_id);
            self.append_assistant_text(&SpecCommand::build_tasks_no_plan_error(&spec_id));
            return std::ops::ControlFlow::Break(());
        }

        // Generate TASKS.md content from the task table. A
        // malformed table is reported as a parse error rather
        // than silently treated as "no tasks" (FUNC-024).
        let tasks_md = match SpecCommand::build_tasks_md(&spec_id, &title, &plan_md) {
            Ok(Some(md)) => md,
            Ok(None) => {
                self.status = crate::status_text::spec_no_tasks(&spec_id);
                self.append_assistant_text(&SpecCommand::build_tasks_no_tasks_error(&spec_id));
                return std::ops::ControlFlow::Break(());
            }
            Err(e) => {
                self.status = format!("spec: PLAN.md parse error for {}", spec_id);
                self.append_assistant_text(&format!(
                    "From: /spec tasks\n\n**Error:** failed to parse \
                                     `specs/{spec_id}/PLAN.md`: {e}"
                ));
                return std::ops::ControlFlow::Break(());
            }
        };

        // Write TASKS.md atomically
        let tasks_path = specs_root.join(&spec_id).join("TASKS.md");
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let write_result = tokio::task::block_in_place(|| {
            rt.block_on(async {
                codemason_specs::io::SpecIo::atomic_write(&tasks_path, &tasks_md).await
            })
        });

        match write_result {
            Ok(()) => {
                // Count tasks for the completion message
                let task_count = codemason_specs::PlanParser::parse(&plan_md)
                    .map(|t| t.len())
                    .unwrap_or(0);

                // FR-013, T-023: also generate quickstart.md
                // with key validation scenarios from SPEC.md
                let quickstart_path = specs_root.join(&spec_id).join("quickstart.md");
                // `/spec plan` has the agent write a runnable quickstart; the
                // mechanical one is only the fallback, so it never replaces it.
                let model_written = std::fs::read_to_string(&quickstart_path) // no-error-ok: absent file means no model quickstart
                    .is_ok_and(|existing| !SpecCommand::is_generated_quickstart(&existing));
                let quickstart_md = if model_written {
                    None
                } else {
                    SpecCommand::build_quickstart_md(&spec_id, &title, &spec_md)
                };
                let quickstart_written = match &quickstart_md {
                    Some(qs_md) => {
                        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                        let qs_result = tokio::task::block_in_place(|| {
                            rt.block_on(async {
                                codemason_specs::io::SpecIo::atomic_write(&quickstart_path, qs_md)
                                    .await
                            })
                        });
                        qs_result.is_ok()
                    }
                    None => false,
                };

                self.append_assistant_text(&SpecCommand::build_tasks_completion_message(
                    &spec_id, task_count,
                ));
                self.push_log_no_agent(
                    crate::app::LogLevel::Info,
                    SpecCommand::build_tasks_log(&spec_id),
                );
                if quickstart_written {
                    self.status = format!(
                        "{} + quickstart.md",
                        crate::status_text::spec_tasks_written(&spec_id, task_count)
                    );
                } else if model_written {
                    self.status = crate::status_text::spec_tasks_written_quickstart_kept(
                        &spec_id, task_count,
                    );
                } else {
                    self.status = crate::status_text::spec_tasks_written(&spec_id, task_count);
                }
            }
            Err(e) => {
                self.status = format!("spec: failed to write TASKS.md: {}", e);
                self.append_assistant_text(&format!(
                    "From: /spec tasks\n\n**Error:** Failed \
                                     to write `specs/{}/TASKS.md`: {}",
                    spec_id, e
                ));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Feedback` arm.
    ///
    /// Returns `Break` where the arm returns early, so `slash_spec`
    /// forwards it to the dispatcher exactly as before.
    async fn spec_feedback(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        note: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        let working_dir = self.cwd_path.clone();
        let specs_root = working_dir.join("specs");

        // Validate spec ID format
        let Some(sid) = self.spec_id_or_report("feedback", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };

        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();

        // Read spec to validate it exists and get title + existing FEEDBACK.md
        let spec_id_owned = spec_id.clone();
        let note_owned = note.clone();
        let result: Result<(String, String), String> =
                            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
                            tokio::task::block_in_place(|| {
                                rt.block_on(async {
                                    let spec = match mgr.read_spec(&sid).await {
                                        Ok(s) => s,
                                        Err(_e) => {
                                            return Err(spec_not_found(&mgr, &spec_id_owned).await);
                                        }
                                    };
                                    Ok((spec.title.clone(), spec.feedback_md.clone()))
                                })
                            });

        let (title, existing_feedback) = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec feedback\n\n**Error:** {}", e));
                return std::ops::ControlFlow::Break(());
            }
        };

        // Build the updated FEEDBACK.md content
        let updated_feedback =
            SpecCommand::append_feedback_note(&existing_feedback, &title, &note_owned);

        // Write FEEDBACK.md to disk
        let feedback_path = specs_root.join(sid.dir_name()).join("FEEDBACK.md");
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let write_result: Result<(), String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                codemason_specs::io::SpecIo::atomic_write(&feedback_path, &updated_feedback)
                    .await
                    .map_err(|e| e.to_string())
            })
        });

        match write_result {
            Ok(()) => {
                self.append_assistant_text(&SpecCommand::build_feedback_message(
                    &spec_id,
                    &note_owned,
                ));
                self.push_log_no_agent(
                    crate::app::LogLevel::Info,
                    SpecCommand::build_feedback_log(&spec_id, &note_owned),
                );
                self.status = SpecCommand::build_feedback_status(&spec_id);
            }
            Err(e) => {
                self.status = format!("spec: failed to write FEEDBACK.md: {}", e);
                self.append_assistant_text(&format!(
                    "From: /spec feedback\n\n**Error:** Failed to \
                                     write `specs/{}/FEEDBACK.md`: {}",
                    spec_id, e
                ));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the cross-artifact analysis for one spec.
    ///
    /// Reads `TASKS.md` (absent is fine) and, when `sdd.constitution` is on,
    /// `specs/CONSTITUTION.md`, then calls the pure
    /// [`codemason_specs::analyze_spec`]. Writes nothing.
    fn spec_analysis(
        &self,
        spec: &codemason_specs::Spec,
    ) -> Result<Vec<codemason_specs::AnalysisFinding>, String> {
        let specs_root = self.cwd_path.join("specs");
        let tasks_path = specs_root.join(spec.id.dir_name()).join("TASKS.md");
        let tasks_md = match std::fs::read_to_string(&tasks_path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {}: {e}", tasks_path.display())),
        };
        let constitution_on = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd
            .constitution;
        let constitution = if constitution_on {
            codemason_specs::Constitution::load(&specs_root)
                .map_err(|e| format!("cannot read CONSTITUTION.md: {e}"))?
        } else {
            codemason_specs::Constitution::empty()
        };
        Ok(codemason_specs::analyze_spec(
            spec,
            tasks_md.as_deref(),
            &constitution,
        ))
    }

    /// Run the `/spec` `SpecCommand::Analyze` arm.
    ///
    /// Prints the deterministic report; with `deep` it also asks the agent
    /// for a read-only review. Never writes a file.
    ///
    /// Returns `Break` when the spec cannot be read.
    async fn spec_analyze(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        deep: bool,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        let Some(sid) = self.spec_id_or_report("analyze", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let read: Result<codemason_specs::Spec, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                match mgr.read_spec(&sid).await {
                    Ok(s) => Ok(s),
                    Err(_e) => Err(spec_not_found(&mgr, &spec_id).await),
                }
            })
        });
        let analysis = read.and_then(|spec| {
            let findings = self.spec_analysis(&spec)?;
            Ok((spec, findings))
        });
        let (spec, findings) = match analysis {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec analyze\n\n**Error:** {e}"));
                return std::ops::ControlFlow::Break(());
            }
        };

        let report = codemason_specs::format_analysis(&spec_id, &findings);
        self.append_assistant_text(&format!("From: /spec analyze\n\n{report}"));
        self.status = crate::status_text::spec_analysed(&spec_id, findings.len());
        if !deep {
            return std::ops::ControlFlow::Continue(());
        }

        let tasks_md = std::fs::read_to_string(
            self.cwd_path
                .join("specs")
                .join(spec.id.dir_name())
                .join("TASKS.md"),
        )
        .unwrap_or_default(); // no-error-ok: TASKS.md is optional; spec_analysis already surfaced a real read error
        let prompt = SpecCommand::build_analyze_prompt(
            &spec_id,
            &spec.spec_md,
            &spec.plan_md,
            &tasks_md,
            &report,
        );
        let sid_msg = self.session.session_id.clone().unwrap_or_default();
        self.session
            .messages
            .push(Message::user_text(&sid_msg, &prompt));
        let agent = self.select_general_agent();
        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = format!("spec: reviewing {spec_id}");

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor
                .process_message(&sid_msg, &prompt, &agent, flag)
                .await
            {
                tracing::warn!(error = %e, "spec: analyze review failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid_msg,
                    error: format!("spec analyze review failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Converge` arm.
    ///
    /// Collects the files changed since implementation started and hands
    /// them, with SPEC.md and PLAN.md, to the agent, which checks every
    /// requirement against the code, appends `Converge:` tasks for the unmet
    /// ones and logs the verdict in `CONVERGENCE.md`.
    ///
    /// Returns `Break` when the spec cannot be read, so `slash_spec`
    /// forwards it to the dispatcher.
    async fn spec_converge(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;
        use codemason_specs::converge::{implementation_start, next_task_id};

        let Some(sid) = self.spec_id_or_report("converge", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<codemason_specs::Spec, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let spec = match mgr.read_spec(&sid).await {
                    Ok(s) => s,
                    Err(_e) => return Err(spec_not_found(&mgr, &spec_id).await),
                };
                if spec.status == codemason_specs::spec::SpecStatus::Archived {
                    return Err(format!(
                        "spec: '{spec_id}' is archived and cannot be updated"
                    ));
                }
                Ok(spec)
            })
        });
        let spec = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec converge\n\n**Error:** {e}"));
                return std::ops::ControlFlow::Break(());
            }
        };

        let changes =
            codemason_specs::git::changes_since(&self.cwd_path, implementation_start(&spec));
        let next_id = next_task_id(&spec.plan_md);
        self.append_assistant_text(&format!(
            "From: /spec converge\n\nChecking every requirement in `specs/{spec_id}/SPEC.md` \
             against the code. Unmet requirements get `Converge:` tasks from {next_id} in \
             PLAN.md; the verdict is logged in `specs/{spec_id}/CONVERGENCE.md`."
        ));
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let prompt = SpecCommand::build_converge_prompt(
            &spec_id,
            &spec.spec_md,
            &spec.plan_md,
            &changes,
            &next_id,
            &today,
        );
        let sid_msg = self.session.session_id.clone().unwrap_or_default();
        self.session
            .messages
            .push(Message::user_text(&sid_msg, &prompt));

        let agent = self.select_general_agent();
        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = crate::status_text::spec_converging(&spec_id);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor
                .process_message(&sid_msg, &prompt, &agent, flag)
                .await
            {
                tracing::warn!(error = %e, "spec: converge failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid_msg,
                    error: format!("spec converge failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Checklist` arm.
    ///
    /// Hands SPEC.md, PLAN.md and any existing checklist of the same name to
    /// the agent, which writes `specs/<id>/checklists/<focus>.md` with every
    /// item unticked.
    ///
    /// Returns `Break` when the spec cannot be read or the focus has no
    /// usable name, so `slash_spec` forwards it to the dispatcher.
    async fn spec_checklist(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        focus: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;
        use codemason_specs::checklist::{CHECKLISTS_DIR, checklist_file_name};

        let Some(sid) = self.spec_id_or_report("checklist", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };
        let Some(file_name) = checklist_file_name(focus.as_deref()) else {
            self.append_assistant_text(
                "From: /spec checklist\n\n**Error:** the focus needs at least one letter \
                 or digit, e.g. `/spec checklist <spec-id> security`.",
            );
            self.status = crate::status_text::SPEC_CHECKLIST_NO_NAME.to_string();
            return std::ops::ControlFlow::Break(());
        };
        let mgr = spec_manager();
        let path = mgr
            .root()
            .join(&spec_id)
            .join(CHECKLISTS_DIR)
            .join(&file_name);
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<(String, String, Option<String>), String> =
            tokio::task::block_in_place(|| {
                rt.block_on(async {
                    let spec = match mgr.read_spec(&sid).await {
                        Ok(s) => s,
                        Err(_e) => return Err(spec_not_found(&mgr, &spec_id).await),
                    };
                    if spec.status == codemason_specs::spec::SpecStatus::Archived {
                        return Err(format!(
                            "spec: '{spec_id}' is archived and cannot be updated"
                        ));
                    }
                    // A missing file is the normal case: the agent creates it.
                    let existing = tokio::fs::read_to_string(&path).await.ok(); // no-error-ok: absent file means a new checklist
                    Ok((spec.spec_md, spec.plan_md, existing))
                })
            });
        let (spec_md, plan_md, existing) = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec checklist\n\n**Error:** {e}"));
                return std::ops::ControlFlow::Break(());
            }
        };

        let verb = if existing.is_some() {
            "Extending"
        } else {
            "Writing"
        };
        self.append_assistant_text(&format!(
            "From: /spec checklist\n\n{verb} `specs/{spec_id}/{CHECKLISTS_DIR}/{file_name}`. \
             Tick each item yourself once SPEC.md satisfies it; `/spec impl` waits \
             until every item is ticked."
        ));
        let prompt = SpecCommand::build_checklist_prompt(
            &spec_id,
            &spec_md,
            &plan_md,
            &file_name,
            focus.as_deref(),
            existing.as_deref(),
        );
        let sid_msg = self.session.session_id.clone().unwrap_or_default();
        self.session
            .messages
            .push(Message::user_text(&sid_msg, &prompt));

        let agent = self.select_general_agent();
        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = crate::status_text::spec_writing_checklist(&spec_id);

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor
                .process_message(&sid_msg, &prompt, &agent, flag)
                .await
            {
                tracing::warn!(error = %e, "spec: checklist failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid_msg,
                    error: format!("spec checklist failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Clarify` arm.
    ///
    /// Finds the spec's open questions in code; with none it reports that and
    /// asks nothing, otherwise it hands the list to the agent, which asks the
    /// user up to five of them and writes each answer into `SPEC.md`.
    ///
    /// Returns `Break` when the spec cannot be read, so `slash_spec`
    /// forwards it to the dispatcher.
    async fn spec_clarify(
        &mut self,
        spec_manager: &(impl Fn() -> SpecManager + Sync),
        spec_id: String,
        focus: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        use codemason_specs::SpecCommand;

        let Some(sid) = self.spec_id_or_report("clarify", &spec_id) else {
            return std::ops::ControlFlow::Break(());
        };
        let mgr = spec_manager();
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let result: Result<String, String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                let spec = match mgr.read_spec(&sid).await {
                    Ok(s) => s,
                    Err(_e) => return Err(spec_not_found(&mgr, &spec_id).await),
                };
                if spec.status == codemason_specs::spec::SpecStatus::Archived {
                    return Err(format!(
                        "spec: '{spec_id}' is archived and cannot be updated"
                    ));
                }
                Ok(spec.spec_md)
            })
        });
        let spec_md = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = crate::status_text::spec_failed(&e);
                self.append_assistant_text(&format!("From: /spec clarify\n\n**Error:** {e}"));
                return std::ops::ControlFlow::Break(());
            }
        };

        let findings = codemason_specs::clarify_findings(&spec_md);
        if findings.is_empty() {
            self.append_assistant_text(&format!(
                "From: /spec clarify\n\nNo open questions in `specs/{spec_id}/SPEC.md`: \
                 no `[NEEDS CLARIFICATION]` markers, vague terms or undefined acronyms."
            ));
            self.status = format!("spec: {spec_id} has no open questions");
            return std::ops::ControlFlow::Continue(());
        }

        self.append_assistant_text(&format!(
            "From: /spec clarify\n\nFound {} open question(s) in `specs/{spec_id}/SPEC.md`; \
             asking up to five, one at a time.",
            findings.len()
        ));
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let prompt = SpecCommand::build_clarify_prompt(
            &spec_id,
            &spec_md,
            &findings,
            focus.as_deref(),
            &today,
        );
        let sid_msg = self.session.session_id.clone().unwrap_or_default();
        self.session
            .messages
            .push(Message::user_text(&sid_msg, &prompt));

        let agent = self.select_general_agent();
        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = format!("spec: clarifying {spec_id}");

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor
                .process_message(&sid_msg, &prompt, &agent, flag)
                .await
            {
                tracing::warn!(error = %e, "spec: clarify failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid_msg,
                    error: format!("spec clarify failed: {e}"),
                });
            }
        });
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/spec` `SpecCommand::Constitution` arm.
    ///
    /// Creates `specs/CONSTITUTION.md` from the default articles when it is
    /// missing. Without a request it shows the file; with one it hands the
    /// amendment to the agent, which must log it with rationale and
    /// compatibility (FR-016).
    async fn spec_constitution(&mut self, request: Option<String>) {
        use codemason_specs::{Constitution, ConstitutionTemplate, SpecCommand};

        let specs_root = self.cwd_path.join("specs");
        let path = Constitution::path(&specs_root);
        let rt = tokio::runtime::Handle::current();
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let loaded: Result<(String, bool), String> = tokio::task::block_in_place(|| {
            rt.block_on(async {
                match tokio::fs::read_to_string(&path).await {
                    Ok(content) => Ok((content, false)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        // A project override replaces the default articles.
                        let content = codemason_specs::templates::project_template(
                            &specs_root,
                            "constitution",
                        )
                        .unwrap_or_else(ConstitutionTemplate::generate);
                        tokio::fs::create_dir_all(&specs_root)
                            .await
                            .map_err(|e| e.to_string())?;
                        codemason_specs::io::SpecIo::atomic_write(&path, &content)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((content, true))
                    }
                    Err(e) => Err(e.to_string()),
                }
            })
        });
        let (content, created) = match loaded {
            Ok(v) => v,
            Err(e) => {
                self.status = format!("spec: constitution: {e}");
                self.append_assistant_text(&format!(
                    "From: /spec constitution\n\n**Error:** cannot read or create \
                     `specs/CONSTITUTION.md`: {e}"
                ));
                return;
            }
        };

        let enabled = codemason_agent::Config::load_for(&self.cwd_path)
            .unwrap_or_default()
            .sdd
            .constitution;
        let mut header = String::from("From: /spec constitution\n\n");
        if created {
            header.push_str("Created `specs/CONSTITUTION.md` from the default articles.\n\n");
        }
        if !enabled {
            header.push_str(
                "Note: `sdd.constitution` is off in `codemason.json`, so `/spec plan` and \
                 `/spec validate` ignore the constitution until you turn it on.\n\n",
            );
        }

        let Some(request) = request else {
            self.append_assistant_text(&format!("{header}{content}"));
            self.status = "spec: constitution".to_string();
            return;
        };

        self.append_assistant_text(&format!("{header}Amending the constitution: {request}"));
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let prompt = SpecCommand::build_constitution_amend_prompt(&request, &content, &today);
        let sid = self.session.session_id.clone().unwrap_or_default();
        self.session
            .messages
            .push(Message::user_text(&sid, &prompt));

        let agent = self.select_general_agent();
        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = "spec: amending constitution".to_string();

        let event_bus = self.event_bus.clone();
        tokio::spawn(async move {
            if let Err(e) = processor.process_message(&sid, &prompt, &agent, flag).await {
                tracing::warn!(error = %e, "spec: constitution amendment failed");
                event_bus.publish(codemason_agent::event::Event::AgentError {
                    session_id: sid,
                    error: format!("spec constitution amendment failed: {e}"),
                });
            }
        });
    }
}

/// The "spec not found" error text, listing the specs that do exist (or
/// "(none found)" when there are none or they cannot be listed).
async fn spec_not_found(mgr: &SpecManager, spec_id: &str) -> String {
    let available: Vec<String> = match mgr.discover_specs().await {
        Ok(specs) => specs
            .iter()
            .map(|s| format!("  - {} ({})", s.id, s.status.as_str()))
            .collect(),
        Err(_) => vec![],
    };
    let avail_str = if available.is_empty() {
        "  (none found)".to_string()
    } else {
        available.join("\n")
    };
    format!("Spec `{spec_id}` not found.\n\nAvailable specs:\n{avail_str}")
}

/// Unticked checklist items for the spec in `spec_dir`. With `seed`, a spec
/// that has no `checklists/` directory first gets the default
/// `checklists/requirements.md` (the `sdd.quality_checklists` flag), so its
/// first implementation run waits for the requirements to be signed off.
fn spec_checklist_items(
    spec_dir: &std::path::Path,
    title: &str,
    seed: bool,
) -> Result<Vec<codemason_specs::checklist::ChecklistItem>, codemason_specs::SpecError> {
    use codemason_specs::checklist::{
        CHECKLISTS_DIR, default_requirements_checklist, load_unchecked,
    };

    let dir = spec_dir.join(CHECKLISTS_DIR);
    if seed && !dir.exists() {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("requirements.md"),
            default_requirements_checklist(title),
        )?;
    }
    load_unchecked(spec_dir)
}

/// The template instructions for the project overrides that exist among
/// `files` (`(template name, file name)` pairs), for appending to a
/// generation prompt; empty when the project overrides none of them.
fn template_overrides(
    specs_root: &std::path::Path,
    spec_id: &str,
    files: &[(&str, &str)],
) -> String {
    files
        .iter()
        .filter_map(|(name, file)| {
            codemason_specs::templates::project_template(specs_root, name).map(|t| {
                codemason_specs::SpecCommand::build_template_instruction(
                    &format!("specs/{spec_id}/{file}"),
                    &t,
                )
            })
        })
        .collect()
}
