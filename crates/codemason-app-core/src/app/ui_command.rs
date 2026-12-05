//! The UI operations a frontend invokes directly, without slash-command text.
//!
//! A menu, ribbon, status chip or dialog button names one [`UiCommand`] and
//! calls [`App::run_ui_command`]; app-core then calls the same backend method
//! the corresponding `/command` handler calls. Nothing is parsed from a
//! string and nothing is queued: a click runs now, whatever the turn is doing,
//! exactly as the ribbon's own panel toggles already do.
//!
//! This exists because a click used to be turned into a `/<command>` line and
//! fed to [`App::run_or_queue_slash_command`], which queues while a turn runs.
//! A menu that did nothing until the agent finished looked broken (UI-01), and
//! the line could also land in the prompt or the input history.
//!
//! Operations that need more than a click can carry (a swarm goal, a template
//! name) are not variants here: the frontend asks for the data in its own
//! dialog first and calls the matching method with the answer
//! ([`App::start_swarm`], [`App::apply_template`]), so the data never travels
//! as command text either.
//!
//! The slash commands themselves are unchanged: typing `/undo` still goes
//! through the parser, because a typed command *is* text.

use codemason_connectors::CategoryFilter;
use codemason_plugins::StoreKind;

use crate::app::App;
use crate::app::state::LogLevel;

/// One UI operation a frontend runs directly.
///
/// Every variant is data-free so it can live in a `static` ribbon table; an
/// operation that needs data takes a method argument instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    /// Start a session in the focused session's directory.
    NewSession,
    /// List the open sessions in the message window.
    ListSessions,
    /// Remove the last turn: its messages and the files it changed.
    Undo,
    /// Put back the last undone turn.
    Redo,
    /// Copy the rendered transcript to the clipboard.
    CopyTranscript,
    /// Compact the conversation now.
    Compact,
    /// Ask the window to close.
    Quit,
    /// Open the provider setup dialog.
    Provider,
    /// Open the model picker.
    Model,
    /// Open the agent picker.
    Agent,
    /// Open the loop setup form.
    Loop,
    /// Open the template picker, whose answer [`App::apply_template`] applies.
    ///
    /// The operation itself needs a template name and its arguments, so this
    /// variant only opens the dialog; the frontend passes the answer as a value.
    Template,
    /// Continue a halted agent.
    Resume,
    /// Open the Claude plugin catalogue.
    Plugins,
    /// Open the connector catalogue.
    Connectors,
    /// Scan for MCP servers and open the discovery dialog.
    McpDiscover,
    /// Open the theme picker.
    Theme,
    /// Print the focused session's cost summary.
    Cost,
    /// Print usage across sessions.
    Stats,
    /// Run the environment diagnostics.
    Doctor,
    /// Print the command list.
    Help,
    /// Turn GCF tool-result encoding on (`true`) or off.
    Gcf(bool),
    /// Turn the code index on (`true`) or off.
    CodeIndex(bool),
    /// Turn activity logging on (`true`) or off.
    ActivityLog(bool),
    /// Turn autopilot on (`true`) or off.
    Autopilot(bool),
    /// Turn per-edit logging on (`true`) or off.
    EditLog(bool),
    /// Turn OTLP telemetry export on (`true`) or off.
    Telemetry(bool),
    /// Turn YOLO mode on (`true`) or off.
    Yolo(bool),
    /// Bring the Auto-fix pane to the front.
    ///
    /// The status bar's Auto-fix chip is an assist chip, so pressing it has to
    /// do what an assist chip does: it shows the pane that carries the same
    /// facts in full, rather than being a control that looks pressable and
    /// does nothing.
    AutofixPanel,
}

impl App {
    /// Run `command` now, bypassing the slash-command parser and its queue.
    ///
    /// Each arm calls the backend the `/command` handler calls, so the state,
    /// status line and log entry are identical to a typed command's; only the
    /// queueing and the text parsing are skipped. The status auto-expiry timer
    /// is armed afterwards (as after a typed command), and is a no-op for a
    /// command that started background work or that left the status alone.
    pub async fn run_ui_command(&mut self, command: UiCommand) {
        // Remember the status line and the expiry state that owns it, so an
        // operation that leaves the status alone can leave the timer alone too
        // (see the arm below, and `App::execute_slash_command`).
        let status_before = self.status.clone();
        let expiry_before = self.status_set_at;
        let snapshot_before = std::mem::take(&mut self.status_snapshot);

        match command {
            UiCommand::NewSession => {
                // A new session asks for its name first, as the project
                // menu's `New session` does. Outside any project there is no
                // heading to name, so the session is started directly, as
                // `/session new` does.
                match self.focused_project() {
                    Ok(project) => {
                        if let Err(message) =
                            crate::new_session_dialog::open(self, &project.id, false)
                        {
                            self.status = format!("[warn] session: {message}");
                        }
                    }
                    Err(_) => {
                        if let Err(message) = self.open_new_session() {
                            self.status = format!("[warn] session: {message}");
                        }
                    }
                }
            }
            UiCommand::ListSessions => self.handle_session_command("list"),
            UiCommand::Undo => self.handle_undo().await,
            UiCommand::Redo => self.handle_redo().await,
            UiCommand::CopyTranscript => self.slash_clip(),
            UiCommand::Compact => self.start_compaction_or_warn(),
            UiCommand::Quit => self.request_quit(),
            UiCommand::Provider => self.slash_provider(""),
            UiCommand::Model => {
                // INTENTIONAL: the picker reports an unavailable model list itself.
                let _ = self.slash_model_picker();
            }
            UiCommand::Agent => {
                // INTENTIONAL: the picker reports its own failures in the status line.
                let _ = self.slash_agent("");
            }
            UiCommand::Loop => crate::app::open_loop_setup(self),
            UiCommand::Template => {
                // The dialog is frontend state, so a frontend opens it before
                // calling `run_ui_command`; reaching this arm means one did not.
                tracing::debug!("the template picker is opened by the frontend");
            }
            UiCommand::Resume => {
                // INTENTIONAL: a non-halted agent is reported in the status line.
                let _ = self.slash_resume("");
            }
            UiCommand::Plugins => {
                self.open_plugin_store_category(StoreKind::Claude, "", false, CategoryFilter::all())
            }
            UiCommand::Connectors => {
                self.open_connector_catalogue("", CategoryFilter::all(), false);
            }
            UiCommand::McpDiscover => {
                // INTENTIONAL: the discovery dialog reports its own failures.
                let _ = self.slash_mcp("discover").await;
            }
            UiCommand::Theme => self.open_theme_picker(),
            UiCommand::Cost => {
                // INTENTIONAL: an empty summary is reported in the message window.
                let _ = self.slash_cost();
            }
            UiCommand::Stats => self.handle_stats_command(""),
            UiCommand::Doctor => {
                // INTENTIONAL: the report arrives when the checks finish.
                let _ = self.slash_doctor("").await;
            }
            UiCommand::Help => self.slash_help(),
            UiCommand::Gcf(on) => self.set_gcf_enabled(on),
            UiCommand::CodeIndex(on) => self.set_code_index_enabled(on),
            UiCommand::ActivityLog(on) => self.set_activity_log_enabled(on),
            UiCommand::Autopilot(on) => self.set_autopilot_enabled(on),
            UiCommand::EditLog(on) => self.set_edit_log_enabled(on),
            UiCommand::Telemetry(on) => self.set_telemetry_toggled(on),
            UiCommand::Yolo(on) => {
                // INTENTIONAL: a failed save is reported in the status line and the log.
                let _ = self.set_yolo_enabled(on);
            }
            UiCommand::AutofixPanel => self.set_autofix_panel_shown(true),
        }
        if self.status == status_before {
            // The operation did not change the status line, so it must not
            // start an expiry timer for it: arming would snapshot a value this
            // operation does not own and `poll_status_expiry` would overwrite
            // an untimed hint with "ready". Put back the timer state the status
            // already had.
            self.status_set_at = expiry_before;
            self.status_snapshot = snapshot_before;
        } else {
            // As a typed command does: the status returns to "ready" after the
            // grace period. `arm_status_expiry` leaves `[wait]` and `[warn]`
            // alone.
            self.arm_status_expiry();
        }
    }

    /// Turn GCF tool-result encoding on or off, persisting the choice.
    ///
    /// The same path as `/gcf on|off`: a failed save still applies the change
    /// to the live session, and the status line says it is unsaved.
    pub(crate) fn set_gcf_enabled(&mut self, enable: bool) {
        let sub = if enable { "on" } else { "off" };
        match codemason_config::gcf::persist_gcf(enable) {
            Ok(()) => {
                // FR-002: invalidate the cached config so the next turn picks
                // up the newly-saved file.
                self.session_processor.invalidate_config_cache();
                self.append_assistant_text(&format!(
                    "From: /gcf {sub}\n\n\u{2705} GCF encoding of tool results {} \
                     (persisted to the config file).",
                    if enable { "enabled" } else { "disabled" }
                ));
                self.status = format!("gcf: {sub}");
            }
            Err(e) => {
                // FR-002: the in-memory toggle still applies to the live
                // session when saving fails; the status says it is unsaved.
                codemason_config::gcf::set_enabled(enable);
                self.append_assistant_text(&format!(
                    "From: /gcf {sub}\n\n\u{26a0} GCF encoding {} for this session, but \
                     saving the config failed: {e} (unsaved).",
                    if enable { "enabled" } else { "disabled" }
                ));
                self.status = format!("gcf: {sub} (unsaved)");
            }
        }
    }

    /// Turn the code index on or off, persisting `code_index.enabled`.
    ///
    /// `on` starts the watcher when the index is already built; `off` stops
    /// the watcher and drops the live index. A failed save keeps the change
    /// for this session and says so.
    pub(crate) fn set_code_index_enabled(&mut self, enable: bool) {
        if enable {
            self.codeindex_on();
        } else {
            self.codeindex_off();
        }
    }

    /// Turn activity logging on or off, persisting the choice.
    pub(crate) fn set_activity_log_enabled(&mut self, enable: bool) {
        let sub = if enable { "on" } else { "off" };
        match codemason_config::activity_log::persist_activity_log(enable) {
            Ok(()) => {
                self.append_assistant_text(&format!(
                    "From: /alog {sub}\n\n\u{2705} Activity logging {}.",
                    if enable { "enabled" } else { "disabled" }
                ));
                self.status = format!("alog: {sub}");
            }
            Err(e) => {
                self.append_assistant_text(&format!(
                    "From: /alog {sub}\n\n\u{26a0} Failed to persist activity-log state: {e}"
                ));
                self.status = format!("alog: persist failed ({e})");
            }
        }
    }

    /// Turn autopilot on or off.
    ///
    /// `on` starts an unbounded run, as `/autopilot on` without limits does.
    pub(crate) fn set_autopilot_enabled(&mut self, enable: bool) {
        if enable {
            self.start_autopilot(None, None);
            self.append_assistant_text(
                "From: /autopilot\n **Autopilot ON** - agent will run autonomously.\n\
                 Call `task_complete` to signal completion, or `/autopilot off` to stop.",
            );
            self.status = " autopilot".to_string();
            self.push_log_no_agent(LogLevel::Info, "autopilot enabled".to_string());
        } else {
            self.stop_autopilot();
            self.append_assistant_text(
                "From: /autopilot\n **Autopilot OFF** - returning to interactive mode.",
            );
            self.status = "ready".to_string();
            self.status_set_at = None;
            self.push_log_no_agent(LogLevel::Info, "autopilot disabled".to_string());
        }
    }

    /// Turn per-edit logging on or off, persisting the choice.
    pub(crate) fn set_edit_log_enabled(&mut self, enable: bool) {
        let sub = if enable { "on" } else { "off" };
        match codemason_config::edit_log::persist_edit_log(enable) {
            Ok(()) => {
                self.append_assistant_text(&format!(
                    "From: /editlog {sub}\n\n[ok] Edit-operation logging {}.",
                    if enable { "enabled" } else { "disabled" }
                ));
                self.status = format!("editlog: {}", if enable { "enabled" } else { "disabled" });
            }
            Err(e) => {
                self.append_assistant_text(&format!(
                    "From: /editlog {sub}\n\n[warn] Failed to persist edit-log state: {e}"
                ));
                self.status = format!("editlog: persist failed ({e})");
            }
        }
    }

    /// Turn OTLP telemetry export on or off, reporting a refusal in full.
    pub(crate) fn set_telemetry_toggled(&mut self, enable: bool) {
        let sub = if enable { "on" } else { "off" };
        match self.set_telemetry_enabled(enable) {
            Ok(()) => {
                self.append_assistant_text(&format!(
                    "From: /telemetry {sub}\n\n\u{2705} OpenTelemetry metrics and log \
                     export {}.",
                    if enable { "enabled" } else { "disabled" }
                ));
                self.status = format!("telemetry: {sub}");
            }
            Err(e) => {
                self.append_assistant_text(&format!(
                    "From: /telemetry {sub}\n\n[err] Telemetry was not changed: {e}"
                ));
                self.status = format!("telemetry: {sub} failed");
            }
        }
    }

    /// Turn YOLO mode on or off, persisting the choice.
    ///
    /// # Returns
    ///
    /// The new state, or `None` when it could not be persisted (the failure is
    /// reported in the status line and the log).
    pub(crate) fn set_yolo_enabled(&mut self, enable: bool) -> Option<bool> {
        match codemason_config::yolo::persist_yolo(enable) {
            Ok(()) => {
                let label = if enable { "ENABLED [warn]" } else { "disabled" };
                let mut output = format!("From: /yolo\n## YOLO mode {label}\n\n");
                if enable {
                    output.push_str(
                        "All command validation is now **bypassed**:\n\
                         - Bash denied-pattern checks - **off**\n\
                         - Dynamic context allowlist - **off**\n\
                         - MCP config validation - **off**\n\
                         - Obfuscation detection - **off**\n\n\
                         [warn]  The agent can now execute **any** command without \
                         restriction.\n",
                    );
                } else {
                    output.push_str("All safety checks have been **re-enabled**.\n");
                }
                self.append_assistant_text(&output);
                self.status = format!("YOLO mode {label}");
                self.push_log_no_agent(
                    if enable {
                        LogLevel::Warn
                    } else {
                        LogLevel::Info
                    },
                    format!("YOLO mode {label}"),
                );
                Some(enable)
            }
            Err(e) => {
                self.status = format!("[warn] failed to persist YOLO mode: {e}");
                self.append_assistant_text(&format!(
                    "From: /yolo\n[warn] Failed to persist YOLO mode: {e}\n"
                ));
                self.push_log_no_agent(LogLevel::Error, format!("YOLO persist failed: {e}"));
                None
            }
        }
    }

    /// Apply the template `name` with `applied` as its rendered text.
    ///
    /// This is what the template dialog's submit runs and what
    /// `/template <name> [args]` reaches: the transcript gets the report and
    /// the prompt is filled with the rendered text, ready to edit or send.
    ///
    /// # Arguments
    ///
    /// * `name` - the template's name, as the report shows it.
    /// * `applied` - the template rendered with the caller's arguments.
    /// * `placeholders` - the placeholders the template declares, listed in
    ///   the report; empty when it declares none.
    pub fn apply_template(&mut self, name: &str, applied: &str, placeholders: &[String]) {
        let mut output = String::new();
        output.push_str(&format!("## Template: `{name}`\n\n"));
        output.push_str("**Applied Template:**\n\n");
        output.push_str("```markdown\n");
        output.push_str(applied);
        output.push_str("\n```\n\n");

        if !placeholders.is_empty() {
            output.push_str("**Placeholders:** ");
            output.push_str(&placeholders.join(", "));
            output.push_str("\n\n");
        }

        output.push_str("The template has been applied. You can:\n");
        output.push_str("1. Press Enter to send this prompt to the agent\n");
        output.push_str("2. Edit the text above before sending\n");
        output.push_str("3. Type a new command\n");

        self.append_assistant_text(&output);
        self.status = format!("template: applied '{name}'");

        // Fill the prompt with the rendered template so the user can edit or
        // send it; the cursor goes to the end.
        self.session.input = applied.to_string();
        self.session.input_cursor = self.session.input.chars().count();
    }

    /// Register the directory `dir` as a project, reporting it in the message
    /// window.
    ///
    /// The same path as `/project add <dir>`, without the command text: a
    /// folder name with spaces, quotes or a leading `--` is the folder it
    /// names.
    ///
    /// # Arguments
    ///
    /// * `dir` - the chosen directory, inside a permitted root.
    pub fn add_project(&mut self, dir: &std::path::Path) {
        match self.add_project_dir(dir) {
            Ok(text) => {
                self.append_assistant_text(&crate::app::helpers::from_cmd("project add", &text));
                self.status = "project: add".to_string();
            }
            Err(message) => self.status = format!("project: {message}"),
        }
    }
}
