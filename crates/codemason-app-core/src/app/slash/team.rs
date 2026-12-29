//! The `/team` (`/teams`) slash command and its sub-commands.
//!
//! A child of the slash-command dispatcher (`app/slash.rs`), moved out of that
//! file to shorten it (car Z of the 2026-12-05 audit). The dispatcher calls
//! [`App::slash_team`]; the sub-command handlers stay private to this file.

use std::sync::Arc;

use codemason_agent::team::{
    Mailbox, MailboxMessage, MemberStatus, MessageType, TaskStatus, TeamStatus, TeamStore,
    pending_plans, read_hook_failures, render_hook_failures, render_pending_plans,
    render_undelivered, status_label, undelivered_messages,
};

use crate::app::blueprints::{self};

use crate::app::state::{App, LogLevel, PendingForceCleanup};

use crate::app::swarm_team_test::TEAM_TEST_PROMPT;

use super::{TeamSeed, split_delete_args};

impl App {
    /// Run the `/team`, `/teams` slash command.
    ///
    /// Returns `Break` where the command returns early, so the dispatcher
    /// skips its trailing UI-invariant check exactly as before.
    pub(super) async fn slash_team(&mut self, args: &str) -> std::ops::ControlFlow<()> {
        // Split "subcommand rest-of-args"
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(s, r)| (s.trim(), r.trim()));
        let sub = if sub.is_empty() { "status" } else { sub };
        match sub {
            "help" | "--help" | "-h" => {
                self.team_help();
            }
            "status" | "" => {
                self.team_status();
            }
            "create" => {
                if self.team_create(rest).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }

            "show" => {
                if self.team_show(rest).is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            "close" => {
                self.team_close().await;
            }
            "delete" => {
                if self.team_delete(rest).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            "blueprint" | "blueprints" => {
                let working_dir = self.cwd_path.clone();
                let blueprint_dirs = blueprints::list_installed_blueprints(&working_dir);

                if rest.is_empty() {
                    let output =
                        blueprints::render_blueprint_list(&blueprint_dirs, "/team blueprint");
                    self.append_assistant_text(&output);
                    self.status = crate::status_text::TEAM_BLUEPRINTS.to_string();
                } else if let Some(output) = blueprints::render_blueprint_detail(
                    &blueprint_dirs,
                    rest.trim(),
                    "/team blueprint",
                ) {
                    self.append_assistant_text(&output);
                    self.status = crate::status_text::team_blueprint_shown(rest.trim());
                } else {
                    self.status = crate::status_text::blueprint_not_found(rest.trim());
                }
            }
            "message" => {
                if self.team_message(rest).is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            "tasks" => {
                self.team_tasks();
            }
            "clear" => {
                self.team_clear().await;
            }
            "cleanup" => {
                if self.team_cleanup().await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            "forcecleanup" | "force-cleanup" => {
                if self.team_forcecleanup(args).await.is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            // FR-034: the approve/reject action a `plan_pending` row
            // names must be runnable from the same surface that names
            // it. `approve` takes the teammate; `reject` takes the
            // teammate and the feedback the tool requires.
            "approve" | "reject" => {
                if self.team_approve(sub, rest).is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            "focus" => {
                if self.team_focus(rest).is_break() {
                    return std::ops::ControlFlow::Break(());
                }
            }
            // `/team test` injects an exercise prompt that drives the whole
            // team lifecycle end to end, so a broken runtime surfaces as a
            // named failing step instead of "the team did nothing".
            "test" => {
                let outcome = self.inject_swarm_team_test_prompt("team test", TEAM_TEST_PROMPT);
                self.status = match outcome {
                    Ok(()) => "team: self-test started".to_string(),
                    Err(refusal) => format!("team: self-test not started ({})", refusal.message()),
                };
                return std::ops::ControlFlow::Break(());
            }
            _ => {
                self.status = crate::status_text::team_unknown_command(sub);
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("unknown /team subcommand: {}", sub),
                );
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team help`, `/team --help`, `/team -h` sub-command.
    fn team_help(&mut self) {
        let output = "From: /team help
## /team command reference

| Command | Arguments | Description |
|---|---|---|
| `/team help` | none | Show this command reference table. |
| `/team status` | none | Show the currently active team in this session. |
| `/team show [name]` | optional `name` | Show one team in detail, or all registered teams when no name is given. |
| `/team create <blueprint> [name] [context]` | required `blueprint`, optional `name`, optional free-text `context` | Launch a `team-leader` sub-agent that leads a new project-local team (blueprint mandatory) and set it active. |
| `/team close` | none | Close the active team in this session (does not delete on disk). |
| `/team delete <name>` | required `name` | Delete a team from disk (also clears active state if it is active). |
| `/team blueprint [name]` | optional `name` | List all installed blueprints, or show details of a specific blueprint. |
| `/team message <teammate-name> <text>` | required `teammate-name`, required `text` | Send a mailbox message from lead to a teammate. |
| `/team tasks` | none | Show the task table for the active team. |
| `/team clear` | none | Clear/remove the active team task list file. |
| `/team cleanup` | none | Clean up the active team (requires no working teammates). |
| `/team forcecleanup [confirm]` | optional `confirm` | Force cleanup: deactivate every teammate, then remove the team directory. Asks for confirmation unless `confirm` is given. |
| `/team focus [name]` | optional `name` | Focus on a teammate (shows output, routes input). No arg clears focus. |
| `/team approve <teammate-name>` | required `teammate-name` | Approve the pending plan of a `plan_pending` teammate, releasing it to work. |
| `/team reject <teammate-name> <feedback>` | required `teammate-name`, required `feedback` | Reject the pending plan with feedback; the teammate stays `plan_pending` and must resubmit. |
| `/team test` | none | Run a live self-test of the team runtime end to end and report pass/fail per step. |

Alias: `/teams ...` routes to `/team ...` (for example `/teams help`, `/teams show`).

## Requirements and guards

Every subcommand is listed below with three facts that decide whether it will
run. **Active team** is `yes` when the subcommand reads the team this session has
open and refuses with `No active team` when there is none. **Writes disk** is
`yes` when the subcommand writes or removes files under the team directory
(`config.json`, `tasks.json`, the mailboxes, or the directory itself).
**Guard that can refuse it** names the check that stops the command, quoted as
the refusal names it.

| Command | Active team | Writes disk | Guard that can refuse it |
|---|---|---|---|
| `/team help` | no | no | none - always succeeds |
| `/team status` | no (reports the absence) | no | none - reports `No active team` |
| `/team show [name]` | no | no | unknown `name` (`Failed to load team`) |
| `/team create` | no (sets it) | yes | invalid `name`; missing blueprint; no `.codemason/` directory to hold it |
| `/team close` | yes | no | none - reports `No active team to close` |
| `/team delete <name>` | no | yes (removes the directory) | invalid `name`; live members when deleting the active team (`still live`), cleared with `team_shutdown_teammate` or `/team forcecleanup` |
| `/team blueprint` | no | no | unknown blueprint (`not found`) |
| `/team message` | yes | yes (recipient mailbox) | `No active team`; unknown teammate (`not found`) |
| `/team tasks` | yes | no | `no active team`; unreadable `tasks.json` |
| `/team clear` | yes | yes (removes `tasks.json`) | `no active team` |
| `/team cleanup` | yes | yes (removes the directory) | `No active team to clean up`; live members (`still active`), cleared with `team_shutdown_teammate` or `/team forcecleanup` |
| `/team forcecleanup` | yes | yes (removes the directory) | `No active team to clean up`; the confirmation step (`forcecleanup confirmation required`) |
| `/team focus` | yes | no | `No active team`; unknown teammate (lists the available ones) |
| `/team approve` | yes | yes (`config.json`) | `No active team`; the teammate is not `planning` |
| `/team reject` | yes | yes (`config.json`) | `No active team`; missing feedback; the teammate is not `planning` |
| `/team test` | no | no | no session; no model selected; a turn already running; a sub-agent or team agent focused |

A subcommand marked **no** under *active team* still works without one, so it can
be used to find out why a command you expected to work did not.

## Team settings

These live in the team's `config.json` under `settings`. A setting that is
absent keeps its default. `/team show <name>` prints the **effective** value of
every setting below, so a setting that is not being honoured is visible rather
than assumed.

| Setting | Default | Effect |
|---|---|---|
| `max_teammates` | `8` | Maximum concurrent teammates; a spawn over the limit is refused and names the limit and the live count. |
| `require_plan_approval` | `false` | Teammates must submit a plan before writing. |
| `auto_claim_tasks` | `true` | Idle teammates claim the next available task. |
| `watchdog_timeout_secs` | `300` | Seconds a live teammate may go without progress before the watchdog fails it. Widen it for a long build; `0` means the default. |
| `hooks` | none | Quality-gate hooks; a hook that cannot run is recorded in `hook-failures.jsonl` and reported by `/team show` and `team_status`. |";
        self.append_assistant_text(output);
        self.status = crate::status_text::TEAM_HELP.to_string();
    }

    /// Run the `/team status` sub-command.
    fn team_status(&mut self) {
        let mut output = String::from("From: /team status\n");
        if let Some(team) = self.session.active_team.clone() {
            self.ensure_team_manager_for_team(&team.name, None);
            output.push_str(&format!(
                "## Team: {} ({})\n\n",
                team.name,
                format!("{:?}", team.status).to_lowercase()
            ));
            output.push_str(&format!(
                "  * lead (you)  session: {}\n",
                team.lead_session_id
            ));
            if self.session.team_members.is_empty() {
                output.push_str("  (no teammates yet - use team_spawn tool or /team create)\n");
            } else {
                // A Markdown table keeps every member's row on its own line in
                // the GUI's Markdown viewer.
                let rows: Vec<Vec<String>> = self
                    .session
                    .team_members
                    .iter()
                    .map(|m| {
                        // FR-033: the status word comes from the
                        // canonical mapping, never from a Debug
                        // spelling of the variant name.
                        let model_str = m
                            .model_override
                            .as_ref()
                            .map(|mr| format!("{}/{}", mr.provider_id, mr.model_id))
                            .unwrap_or_else(|| "(inherited)".to_string());
                        vec![
                            crate::app::mdtable::cell(&m.name),
                            crate::app::mdtable::cell(status_label(m.status)),
                            crate::app::mdtable::cell(&model_str),
                            crate::app::mdtable::cell(m.current_task_id.as_deref().unwrap_or("-")),
                        ]
                    })
                    .collect();
                output.push('\n');
                output.push_str(&crate::app::mdtable::table(
                    &["Teammate", "Status", "Model", "Task"],
                    rows,
                ));
            }
            output.push_str(&format!(
                "\n{} teammate(s)\n",
                self.session.team_members.len()
            ));
            // FR-020: report messages stranded with a terminated
            // teammate rather than leaving them silently unread.
            let working_dir = self.cwd_path.clone();
            if let Some(store) = TeamStore::load_by_name(&team.name, &working_dir)
                .ok()
                .or_else(|| {
                    codemason_agent::team::find_team_dir(&working_dir, &team.name)
                        .and_then(|dir| TeamStore::load(&dir).ok())
                })
            {
                let undelivered = undelivered_messages(&store);
                let block = render_undelivered(&team.name, &undelivered, 2);
                if !block.is_empty() {
                    output.push('\n');
                    output.push_str(&block);
                }
                // FR-034: name the plan a parked teammate is
                // waiting on, and the action that unblocks it.
                let parked = pending_plans(&store);
                let plans = render_pending_plans(&team.name, &parked, 2);
                if !plans.is_empty() {
                    output.push('\n');
                    output.push_str(&plans);
                }
                // FR-019: a hook that could not be executed is
                // an inert gate, not a passing one.
                let hook_failures = read_hook_failures(&store.dir);
                let hooks = render_hook_failures(&team.name, &hook_failures, 2);
                if !hooks.is_empty() {
                    output.push('\n');
                    output.push_str(&hooks);
                }
            }
        } else {
            output.push_str("No active team.\n\nUse `/team create <blueprint> [name]` to start a team (blueprint required).");
        }
        self.append_assistant_text(&output);
        self.status = crate::status_text::TEAM_STATUS.to_string();
    }

    /// Run the `/team create` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    async fn team_create(&mut self, rest: &str) -> std::ops::ControlFlow<()> {
        if rest.is_empty() {
            self.status = crate::status_text::TEAM_CREATE_USAGE.to_string();
            return std::ops::ControlFlow::Break(());
        }

        // Parse blueprint (mandatory) then optional name
        let mut parts = rest.split_whitespace();
        let blueprint = parts.next().unwrap_or("").to_string();
        let name = parts.next().map(|s| s.to_string());
        // Anything after the name is free-text context for the team leader.
        let context = parts.collect::<Vec<_>>().join(" ");

        if blueprint.is_empty() {
            self.status = crate::status_text::TEAM_CREATE_USAGE.to_string();
            return std::ops::ControlFlow::Break(());
        }

        // Use the supplied name, or generate one from the
        // blueprint and a timestamp when none was given.
        // SEC-codemason-tui-004: slugify the blueprint segment so
        // the generated name is always a valid team name.
        let name = name.unwrap_or_else(|| {
            format!(
                "{}-{}",
                codemason_agent::team::slugify_team_name(&blueprint),
                chrono::Utc::now().format("%Y%m%d-%H-%M-%S")
            )
        });

        // SEC-codemason-tui-004: reject a name that is not a single
        // safe path component before it reaches the store.
        if let Err(e) = codemason_agent::team::validate_team_name(&name) {
            self.status = format!("{e}");
            return std::ops::ControlFlow::Break(());
        }

        let working_dir = self.cwd_path.clone();
        let sid = self.session.session_id.clone().unwrap_or_default();
        // Seeding runs before the leader starts, so a blueprint that is not
        // installed is refused before any leader or team exists.
        let blueprint_installed = blueprints::list_installed_blueprints(&working_dir)
            .iter()
            .any(|installed| installed.name == blueprint);
        if !blueprint_installed {
            self.status = crate::status_text::team_create_failed(format!(
                "{} (see /team blueprint)",
                crate::status_text::blueprint_not_installed(&blueprint)
            ));
            self.push_log_no_agent(
                LogLevel::Error,
                format!(
                    "team create failed: {}",
                    crate::status_text::blueprint_not_installed(&blueprint)
                ),
            );
            return std::ops::ControlFlow::Continue(());
        }
        // The primary is never a team lead: a `team-leader` sub-agent of this
        // session creates and leads the team, and reports back here.
        let Some(agent_manager) = self.session_processor.agent_manager.get().cloned() else {
            self.status =
                crate::status_text::team_create_failed("no agent manager to run its team leader");
            self.push_log_no_agent(
                LogLevel::Error,
                "team create failed: no agent manager to run its team leader".to_string(),
            );
            return std::ops::ControlFlow::Continue(());
        };
        // Capture the currently selected model so the leader and its
        // teammates inherit it.
        let active_model: Option<codemason_agent::agent::ModelRef> =
            self.session.selected_model.as_deref().and_then(|s| {
                s.split_once('/')
                    .map(|(pid, mid)| codemason_agent::agent::ModelRef {
                        provider_id: pid.to_string(),
                        model_id: mid.to_string(),
                    })
            });
        let leader_context = if context.is_empty() {
            format!("Blueprint: {blueprint}.")
        } else {
            format!("Blueprint: {blueprint}. {context}")
        };
        let leader_task =
            codemason_agent::team::leader::leader_task_for_existing_team(&name, &leader_context);
        // The blueprint seed runs inside the launch, after the team exists
        // and before the leader's first step, so the leader's first
        // `team_wait` already sees its teammates. It is issued with
        // `seed_only` as the leader's session (the only session allowed to
        // seed): it applies the blueprint to the existing team and never
        // re-creates a directory a concurrent `/team clear` removed.
        let seed = TeamSeed {
            session_processor: Arc::clone(&self.session_processor),
            event_bus: self.event_bus.clone(),
            storage: self.storage.clone(),
            working_dir: working_dir.clone(),
            team_name: name.clone(),
            blueprint: blueprint.clone(),
            context: context.clone(),
            active_model: active_model.clone(),
        };
        let launched = match codemason_agent::team::leader::launch_leader_for_team_with_seed(
            &agent_manager,
            &sid,
            &working_dir,
            &name,
            &leader_task,
            active_model,
            |leader| seed.run(leader),
        )
        .await
        {
            Ok(launch) => match TeamStore::load_by_name(&launch.team_name, &working_dir) {
                Ok(store) => Ok((launch, store)),
                Err(e) => {
                    // Never leave a leader running for a team this command
                    // cannot show.
                    codemason_agent::team::leader::cancel_leader_for_session(
                        &agent_manager,
                        &launch.leader_session_id,
                    )
                    .await;
                    Err(e)
                }
            },
            Err(e) => Err(e),
        };
        match launched {
            Ok((launch, store)) => {
                let name = store.config.name.clone();
                self.session.team_members = store.config.members.clone();
                self.session.active_team = Some(store.config);
                self.session
                    .team_message_counts
                    .retain(|(team, _), _| team != &name);
                self.session.team_task_counts.clear();
                self.session.team_task_counts_dirty = true;
                self.show_teams = true;
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("[team] Team '{}' created, led by {}", name, launch.task_id),
                );
                self.append_assistant_text(&format!(
                    "From: /team create\nTeam '{}' created.\n\nIts team leader `{}` runs in \
                     the background and reports back here when the team is done.",
                    name, launch.task_id
                ));
                self.status = crate::status_text::team_created(&name);
            }
            Err(e) => {
                self.status = crate::status_text::team_create_failed(format!("{e:#}"));
                self.push_log_no_agent(LogLevel::Error, format!("team create failed: {e:#}"));
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team show` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    fn team_show(&mut self, rest: &str) -> std::ops::ControlFlow<()> {
        let working_dir = self.cwd_path.clone();
        if rest.is_empty() {
            let teams = TeamStore::list_teams(&working_dir);
            let mut output = String::from("From: /team show\n");
            if teams.is_empty() {
                output.push_str("No registered teams found.");
                self.status = crate::status_text::TEAM_SHOW_NONE.to_string();
            } else {
                output.push_str("## Registered teams\n\n");
                // One Markdown table row per team, with the scope and path that
                // used to be a second indented line under each entry.
                let mut rows: Vec<Vec<String>> = Vec::new();
                for (name, dir, is_project_local) in teams {
                    let scope = if is_project_local {
                        "project"
                    } else {
                        "global"
                    };
                    let path = dir.display().to_string();
                    match TeamStore::load(&dir) {
                        Ok(store) => {
                            let team = store.config;
                            rows.push(vec![
                                crate::app::mdtable::cell(&team.name),
                                crate::app::mdtable::cell(
                                    &format!("{:?}", team.status).to_lowercase(),
                                ),
                                crate::app::mdtable::cell(scope),
                                crate::app::mdtable::cell(&team.lead_session_id),
                                team.members.len().to_string(),
                                crate::app::mdtable::cell(&path),
                            ]);
                        }
                        Err(e) => {
                            rows.push(vec![
                                crate::app::mdtable::cell(&name),
                                crate::app::mdtable::cell(&format!("failed to load: {e}")),
                                crate::app::mdtable::cell(scope),
                                "-".to_string(),
                                "-".to_string(),
                                crate::app::mdtable::cell(&path),
                            ]);
                        }
                    }
                }
                output.push_str(&crate::app::mdtable::table(
                    &[
                        "Team",
                        "Status",
                        "Scope",
                        "Lead session",
                        "Teammates",
                        "Path",
                    ],
                    rows,
                ));
                self.status = crate::status_text::TEAM_SHOW_ALL.to_string();
            }
            self.append_assistant_text(&output);
            return std::ops::ControlFlow::Break(());
        }
        match TeamStore::load_by_name(rest, &working_dir) {
            Ok(store) => {
                let team = store.config.clone();
                self.ensure_team_manager_for_team(&team.name, Some(store.dir.clone()));

                let mut output = String::from("From: /team show\n");
                output.push_str(&format!(
                    "## Team: {} ({})\n\n",
                    team.name,
                    format!("{:?}", team.status).to_lowercase()
                ));
                output.push_str(&format!("  * lead-session: {}\n", team.lead_session_id));
                if team.members.is_empty() {
                    output.push_str("  (no teammates yet)\n");
                } else {
                    let rows: Vec<Vec<String>> = team
                        .members
                        .iter()
                        .map(|m| {
                            // FR-033: one status-word mapping.
                            vec![
                                crate::app::mdtable::cell(&m.name),
                                crate::app::mdtable::cell(status_label(m.status)),
                                crate::app::mdtable::cell(&m.agent_id),
                                crate::app::mdtable::cell(m.session_id.as_deref().unwrap_or("-")),
                                crate::app::mdtable::cell(
                                    m.current_task_id.as_deref().unwrap_or("-"),
                                ),
                            ]
                        })
                        .collect();
                    output.push('\n');
                    output.push_str(&crate::app::mdtable::table(
                        &["Teammate", "Status", "Agent", "Session", "Task"],
                        rows,
                    ));
                }
                output.push_str(&format!("\n{} teammate(s)\n", team.members.len()));
                // FR-020: a message whose recipient terminated before
                // reading it is reported here rather than dropped -
                // nothing else will ever drain that mailbox.
                let undelivered = undelivered_messages(&store);
                let block = render_undelivered(&team.name, &undelivered, 2);
                if !block.is_empty() {
                    output.push('\n');
                    output.push_str(&block);
                }
                // FR-034: a `plan_pending` row is reported with
                // its plan and the verdict that resolves it.
                let parked = pending_plans(&store);
                let plans = render_pending_plans(&team.name, &parked, 2);
                if !plans.is_empty() {
                    output.push('\n');
                    output.push_str(&plans);
                }
                // FR-019: an inert hook is reported, with the
                // ledger it was recorded in, so it is never
                // mistaken for a gate that passed.
                let hook_failures = read_hook_failures(&store.dir);
                let hooks = render_hook_failures(&team.name, &hook_failures, 2);
                if !hooks.is_empty() {
                    output.push('\n');
                    output.push_str(&hooks);
                }
                self.append_assistant_text(&output);
                self.status = crate::status_text::team_show(&team.name);
            }
            Err(e) => {
                self.status = crate::status_text::team_load_failed(&e);
                self.push_log_no_agent(
                    LogLevel::Error,
                    format!("team show failed for '{}': {}", rest, e),
                );
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Cancel the running team-leader task that leads `team_name`, found by
    /// the team's recorded `lead_session_id`, so closing or removing a team
    /// never leaves its leader running. A team that cannot be loaded, or a
    /// processor without an agent manager, has no leader to cancel.
    async fn cancel_team_leader(&mut self, team_name: &str) {
        let Some(agent_manager) = self.session_processor.agent_manager.get().cloned() else {
            return;
        };
        let Ok(store) = TeamStore::load_by_name(team_name, &self.cwd_path) else {
            return;
        };
        if codemason_agent::team::leader::cancel_leader_for_session(
            &agent_manager,
            &store.config.lead_session_id,
        )
        .await
        {
            self.push_log_no_agent(
                LogLevel::Info,
                format!("[team] Team '{team_name}': its team leader was cancelled"),
            );
        }
    }

    /// Run the `/team close` sub-command.
    async fn team_close(&mut self) {
        if let Some(team) = self.session.active_team.as_ref() {
            let team_name = team.name.clone();
            // Closing cancels the team's swarm: stop its
            // finalising job first.
            self.stop_swarm_autocomplete(&team_name).await;
            self.cancel_team_leader(&team_name).await;
            // Closed for this session only: the team stays on disk, so a parked
            // session that has it open keeps it.
            self.session.forget_team(&team_name);
            // The team stays on disk, so its teammates stop through the normal
            // shutdown path first: their status there then says `Stopped`, not
            // the `Working` that would keep Cleanup and an unforced
            // `/team delete` refusing a team nothing runs any more. Unbinding
            // the manager (below) only cancels what is left.
            if let Some(manager) = self.session_processor.team_managers.get(&team_name)
                && let Err(e) = manager.shutdown_all().await
            {
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("[team] Team '{team_name}': stopping its teammates failed: {e}"),
                );
            }
            self.drop_team_from_pane(&team_name);
            self.push_log_no_agent(
                LogLevel::Info,
                format!("[team] Team '{}' closed for this session", team_name),
            );
            self.append_assistant_text(&format!(
                "From: /team close\nTeam '{}' closed for this session.",
                team_name
            ));
            self.status = crate::status_text::TEAM_CLOSED.to_string();
        } else {
            self.status = crate::status_text::NO_TEAM_TO_CLOSE.to_string();
        }
    }

    /// Run the `/team delete` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    async fn team_delete(&mut self, rest: &str) -> std::ops::ControlFlow<()> {
        // T-043/FR-045: the explicit `--force` is the
        // confirmation for EVERY named team, not only the
        // session's active one. The flag is split off the name
        // first, so a confirmed delete never reaches the store
        // with `--force` glued onto it.
        let (team_name, force) = split_delete_args(rest);
        if team_name.is_empty() {
            self.status = crate::status_text::TEAM_DELETE_USAGE.to_string();
            return std::ops::ControlFlow::Break(());
        }
        // SEC-codemason-tui-004: the name reaches `remove_dir_all`
        // via the resolved store directory, so it is validated
        // first.
        if let Err(e) = codemason_agent::team::validate_team_name(team_name) {
            self.status = format!("{e}");
            return std::ops::ControlFlow::Break(());
        }
        let name_owned = team_name.to_string();
        let deleting_active = self
            .session
            .active_team
            .as_ref()
            .is_some_and(|team| team.name == name_owned);
        let working_dir = self.cwd_path.clone();
        // FR-022/FR-045: the live-roster guard is the shared
        // `cleanup_refusal` the `team_cleanup` tool uses, so the
        // two surfaces cannot disagree. An unforced delete of a
        // team whose roster has a live member is refused with the
        // next actions named; `--force` is the deliberate override
        // and removes it in this one step.
        let roster: Vec<(String, codemason_agent::team::MemberStatus)> = if deleting_active {
            self.session
                .team_members
                .iter()
                .map(|m| (m.name.clone(), m.status))
                .collect()
        } else {
            TeamStore::load_by_name(team_name, &working_dir)
                .map(|store| {
                    store
                        .config
                        .members
                        .iter()
                        .map(|m| (m.name.clone(), m.status))
                        .collect()
                })
                .unwrap_or_default()
        };
        let forced_live_count = roster.iter().filter(|(_, status)| status.is_live()).count();
        if let Some(refusal) = codemason_agent::team::cleanup_refusal(
            team_name,
            roster.iter().map(|(name, status)| (name.as_str(), *status)),
        )
        .filter(|_| !force)
        {
            // FR-032: the refusal names the team, the live
            // members with their status words, and the commands
            // that clear them.
            self.status = crate::status_text::team_delete_refused(team_name, &refusal);
            self.push_log_no_agent(LogLevel::Warn, refusal);
            return std::ops::ControlFlow::Break(());
        }
        let rest = team_name;
        // Nothing of a finalising job may write into the
        // directory while it is removed (ENOTEMPTY).
        self.stop_swarm_autocomplete(&name_owned).await;
        self.cancel_team_leader(&name_owned).await;
        match TeamStore::load_by_name(rest, &working_dir) {
            Ok(store) => match std::fs::remove_dir_all(&store.dir) {
                Ok(_) => {
                    // Every view, parked ones included: a background view
                    // kept the deleted team open (audit AC-02).
                    self.forget_removed_team(rest, Some(&store.dir));
                    self.push_log_no_agent(
                        LogLevel::Info,
                        format!("[clr]  Team '{}' deleted", rest),
                    );
                    // FR-032: say what the confirmed delete
                    // removed, and whether it overrode a live
                    // roster, so "nothing was forced" is never
                    // guessed from silence.
                    let forced = if force { forced_live_count } else { 0 };
                    let detail = if forced == 0 {
                        "Nothing was forced.".to_string()
                    } else {
                        format!("{forced} live teammate(s) forced.")
                    };
                    self.append_assistant_text(&format!(
                        "From: /team delete\nTeam '{}' deleted.\n{detail}",
                        rest
                    ));
                    self.status = crate::status_text::TEAM_DELETED.to_string();
                }
                Err(e) => {
                    self.status = crate::status_text::team_delete_failed(&e);
                    self.push_log_no_agent(
                        LogLevel::Error,
                        format!("team delete failed for '{}': {}", rest, e),
                    );
                }
            },
            Err(e) => {
                self.status = crate::status_text::team_load_failed(&e);
                self.push_log_no_agent(
                    LogLevel::Error,
                    format!("team delete failed for '{}': {}", rest, e),
                );
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team message` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    fn team_message(&mut self, rest: &str) -> std::ops::ControlFlow<()> {
        let (name, text) = rest
            .split_once(char::is_whitespace)
            .map_or((rest, ""), |(n, t)| (n.trim(), t.trim()));
        if name.is_empty() || text.is_empty() {
            self.status = crate::status_text::TEAM_MESSAGE_USAGE.to_string();
            return std::ops::ControlFlow::Break(());
        }
        let member = self
            .session
            .team_members
            .iter()
            .find(|m| m.name == name)
            .cloned();
        match (self.session.active_team.clone(), member) {
            (Some(team), Some(member)) => {
                let working_dir = self.cwd_path.clone();
                match TeamStore::load_by_name(&team.name, &working_dir) {
                    Ok(store) => {
                        match Mailbox::open(&store.dir, &member.agent_id) {
                            Ok(mb) => {
                                let msg = MailboxMessage::new(
                                    "lead",
                                    &member.agent_id,
                                    MessageType::Message,
                                    text,
                                )
                                // SEC-codemason-team-003: see
                                // send_teammate_message.
                                .with_sender_session(
                                    &self.session.session_id.clone().unwrap_or_default(),
                                );
                                match mb.push(msg) {
                                    Ok(_) => {
                                        self.push_log_no_agent(
                                            LogLevel::Info,
                                            format!("[msg] lead -> {name}: {text}"),
                                        );
                                        self.status = crate::status_text::message_sent(name);
                                    }
                                    Err(e) => {
                                        self.status = crate::status_text::message_send_failed(&e);
                                    }
                                }
                            }
                            Err(e) => {
                                self.status = format!("Failed to open mailbox: {e}");
                            }
                        }
                    }
                    Err(e) => {
                        self.status = crate::status_text::team_load_failed(&e);
                    }
                }
            }
            (None, _) => {
                self.status = crate::status_text::NO_ACTIVE_TEAM.to_string();
            }
            (Some(_), None) => {
                self.status = crate::status_text::teammate_not_found(name);
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team tasks` sub-command.
    fn team_tasks(&mut self) {
        let team_opt = self.session.active_team.clone();
        if let Some(team) = team_opt {
            let working_dir = self.cwd_path.clone();
            match TeamStore::load_by_name(&team.name, &working_dir) {
                Ok(store) => match store.task_store() {
                    Ok(task_store) => match task_store.read() {
                        Ok(task_list) => {
                            let mut output =
                                format!("From: /team tasks\n## Tasks - team '{}'\n\n", team.name);
                            if task_list.tasks.is_empty() {
                                output.push_str("  (no tasks)\n");
                            } else {
                                let rows: Vec<Vec<String>> = task_list
                                    .tasks
                                    .iter()
                                    .map(|task| {
                                        let status = match task.status {
                                            TaskStatus::Pending => "pending",
                                            TaskStatus::InProgress => "in-progress",
                                            TaskStatus::Completed => "completed",
                                            TaskStatus::Cancelled => "cancelled",
                                        };
                                        vec![
                                            crate::app::mdtable::cell(&task.id),
                                            crate::app::mdtable::cell(&task.title),
                                            crate::app::mdtable::cell(status),
                                            crate::app::mdtable::cell(
                                                task.assigned_to.as_deref().unwrap_or("-"),
                                            ),
                                        ]
                                    })
                                    .collect();
                                output.push_str(&crate::app::mdtable::table(
                                    &["ID", "Title", "Status", "Assignee"],
                                    rows,
                                ));
                            }
                            self.append_assistant_text(&output);
                            self.status = crate::status_text::tasks_listed(task_list.tasks.len());
                        }
                        Err(e) => {
                            self.status = format!("Failed to read tasks: {e}");
                        }
                    },
                    Err(e) => {
                        self.status = format!("Failed to open task store: {e}");
                    }
                },
                Err(e) => {
                    self.status = crate::status_text::team_load_failed(&e);
                }
            }
        } else {
            self.append_assistant_text("From: /team tasks\nNo active team.");
            self.status = crate::status_text::NO_TEAM_FOR_TASKS.to_string();
        }
    }

    /// Run the `/team clear` sub-command.
    async fn team_clear(&mut self) {
        let team_opt = self.session.active_team.clone();
        if let Some(team) = team_opt {
            // A finalising job must not write tasks.json while
            // it is removed.
            self.stop_swarm_autocomplete(&team.name).await;
            let working_dir = self.cwd_path.clone();
            match TeamStore::load_by_name(&team.name, &working_dir) {
                Ok(store) => {
                    let tasks_path = store.dir.join("tasks.json");
                    let cleared_count = store
                        .task_store()
                        .ok()
                        .and_then(|s| s.read().ok())
                        .map(|l| l.tasks.len())
                        .unwrap_or(0);
                    let clear_result = if tasks_path.exists() {
                        std::fs::remove_file(&tasks_path)
                    } else {
                        Ok(())
                    };
                    match clear_result {
                        Ok(_) => {
                            self.append_assistant_text(&format!(
                                "From: /team clear\nCleared {} task(s) for team '{}'.",
                                cleared_count, team.name
                            ));
                            self.push_log_no_agent(
                                LogLevel::Info,
                                format!(
                                    "[broom] Cleared {} task(s) from team '{}'",
                                    cleared_count, team.name
                                ),
                            );
                            self.status = crate::status_text::TEAM_TASKS_CLEARED.to_string();
                        }
                        Err(e) => {
                            self.status = format!("Failed to clear tasks: {e}");
                            self.push_log_no_agent(
                                LogLevel::Error,
                                format!("team clear failed for '{}': {}", team.name, e),
                            );
                        }
                    }
                }
                Err(e) => {
                    self.status = crate::status_text::team_load_failed(&e);
                }
            }
        } else {
            self.append_assistant_text("From: /team clear\nNo active team.");
            self.status = crate::status_text::NO_TEAM_FOR_TASKS.to_string();
        }
    }

    /// Run the `/team cleanup` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    async fn team_cleanup(&mut self) -> std::ops::ControlFlow<()> {
        let team_opt = self.session.active_team.clone();
        if let Some(team) = team_opt {
            let working_dir = self.cwd_path.clone();
            let team_name = team.name.clone();
            // FR-022/FR-045: the live-roster guard is the shared
            // `cleanup_refusal` `/team delete` and the `team_cleanup` tool use,
            // so the three surfaces cannot disagree. The on-disk roster is
            // preferred because a destructive action must not be decided by the
            // cached view; the cached one is the fallback when the store cannot
            // be read.
            //
            // The roster is materialised once and both the refusal and the
            // status line are derived from it. Rebuilding the explanation from
            // `session.team_members` instead would let the two disagree: the
            // guard can refuse on a persisted roster the cached view does not
            // have, and the transcript would then list no teammates and claim
            // `0 teammate(s)`.
            let roster: Vec<(String, MemberStatus)> =
                match TeamStore::load_by_name(&team_name, &working_dir) {
                    Ok(store) => store
                        .config
                        .members
                        .iter()
                        .map(|m| (m.name.clone(), m.status))
                        .collect(),
                    Err(_) => self
                        .session
                        .team_members
                        .iter()
                        .map(|m| (m.name.clone(), m.status))
                        .collect(),
                };
            let refusal = codemason_agent::team::cleanup_refusal(
                &team_name,
                roster.iter().map(|(name, status)| (name.as_str(), *status)),
            );
            if let Some(refusal) = refusal {
                let blocking: Vec<String> = codemason_agent::team::blocking_members(
                    roster.iter().map(|(name, status)| (name.as_str(), *status)),
                );

                // Log a warning and render the shared refusal, so the transcript,
                // the log and `/team delete` say the same thing.
                self.push_log_no_agent(LogLevel::Warn, refusal.clone());
                self.append_assistant_text(&format!("From: /team cleanup\n{refusal}"));

                self.status = crate::status_text::team_members_active(blocking.len());
                return std::ops::ControlFlow::Break(());
            }

            // Nothing of a finalising job may write into the
            // directory while it is removed (ENOTEMPTY).
            self.stop_swarm_autocomplete(&team_name).await;
            // Mark the team disbanded under the store's exclusive lock before
            // the directory goes, as the `team_cleanup` tool and the Cleanup
            // dialog do. `TeamManager::spawn_teammate` refuses a team whose
            // status is not `Active` under that same lock, so this is what stops
            // a spawn that loses the race from re-creating `config.json` inside
            // the tree being deleted. The roster is re-checked here for the same
            // reason: the cached view above can be stale.
            //
            // A roster that went live again, or a config that cannot be
            // rewritten, leaves the directory in place. Both are reported and
            // return *before* any session state is cleared: clearing it would
            // report `team cleaned up` about a folder that is still there and
            // still able to drive work.
            let team_dir = codemason_agent::team::find_team_dir(&working_dir, &team_name);
            let removed = match team_dir.clone() {
                Some(dir) => {
                    if let Err(e) = TeamStore::update(&dir, |config| {
                        let blocking: Vec<String> = codemason_agent::team::blocking_members(
                            config.members.iter().map(|m| (m.name.as_str(), m.status)),
                        );
                        if !blocking.is_empty() {
                            anyhow::bail!(
                                "teammate(s) still live or shutting down: {}",
                                blocking.join(", ")
                            );
                        }
                        config.status = TeamStatus::Disbanded;
                        Ok(())
                    }) {
                        return self.report_team_cleanup_failure(
                            &team_name,
                            &format!("its config could not be rewritten: {e}"),
                            false,
                        );
                    }
                    if let Err(e) = std::fs::remove_dir_all(&dir) {
                        return self.report_team_cleanup_failure(
                            &team_name,
                            &format!("its folder could not be removed: {e}"),
                            true,
                        );
                    }
                    true
                }
                // No folder on disk is not a failure: a team created only in
                // memory still has session state worth clearing, which is what
                // `/team cleanup` has always done.
                None => false,
            };
            self.forget_removed_team(&team_name, team_dir.as_deref());
            if removed {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("[clr]  Team '{team_name}' cleaned up"),
                );
                self.append_assistant_text(&format!(
                    "From: /team cleanup\nTeam '{team_name}' cleaned up."
                ));
            } else {
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("Team '{team_name}' state cleared (dir not found)"),
                );
                self.append_assistant_text(&format!(
                    "From: /team cleanup\nTeam '{team_name}' state cleared."
                ));
            }
            self.status = crate::status_text::TEAM_CLEANED_UP.to_string();
        } else {
            self.status = crate::status_text::NO_TEAM_TO_CLEAN_UP.to_string();
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Report `/team cleanup` stopping with the team folder still in place.
    ///
    /// The session's team state is deliberately left alone: clearing it here
    /// would print `team cleaned up` and drop the active team, the roster and the
    /// swarm state for a folder that is still on disk and still able to drive
    /// work, so the next `/team cleanup` would find no active team and the
    /// leftovers would be invisible.
    ///
    /// # Arguments
    ///
    /// * `team_name` - the team the command was operating on.
    /// * `reason` - what failed, phrased to follow the team's name.
    /// * `dir_kept` - whether the folder itself survived, which the transcript
    ///   makes explicit so a partially-torn-down team is not mistaken for an
    ///   untouched one.
    ///
    /// # Returns
    ///
    /// `Break`, matching every other early return from the command.
    fn report_team_cleanup_failure(
        &mut self,
        team_name: &str,
        reason: &str,
        dir_kept: bool,
    ) -> std::ops::ControlFlow<()> {
        let kept = if dir_kept {
            " The team folder is still in place."
        } else {
            ""
        };
        self.push_log_no_agent(
            LogLevel::Error,
            format!("Team '{team_name}' was not cleaned up: {reason}"),
        );
        self.append_assistant_text(&format!(
            "From: /team cleanup\nTeam '{team_name}' was not cleaned up: {reason}.{kept}\n\n\
             The team is still active, so nothing was cleared. Retry once the cause is fixed, \
             or run `/team forcecleanup` to deactivate and remove it regardless."
        ));
        self.status = crate::status_text::team_cleanup_failed(reason);
        std::ops::ControlFlow::Break(())
    }

    /// Run the `/team forcecleanup`, `/team force-cleanup` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    async fn team_forcecleanup(&mut self, args: &str) -> std::ops::ControlFlow<()> {
        // Confirm with the user before destructive operation.
        let confirm_msg = "Are you sure you want to force-cleanup the active team (deactivate teammates and remove on-disk resources)? Press Enter to confirm or Esc to cancel.";
        let args_lower = args.to_lowercase();
        let confirmed = args_lower.split_whitespace().any(|s| s == "confirm");
        if !confirmed {
            // Show interactive confirmation modal state with active members listed.
            // Build list of active teammate names for display in modal.
            let active_names: Vec<String> = self
                .session
                .team_members
                .iter()
                .filter(|m| m.status != MemberStatus::Stopped)
                .map(|m| format!("{} ({})", m.name, m.agent_id))
                .collect();

            let team_name = self
                .session
                .active_team
                .as_ref()
                .map(|t| t.name.clone())
                .unwrap_or_else(|| "<unknown>".to_string());

            self.session.pending_forcecleanup = Some(PendingForceCleanup {
                team_name: team_name.clone(),
                active_members: active_names.clone(),
            });

            // Append assistant text instructing user to press Enter/Esc
            let mut msg = format!("From: /team forcecleanup\n{}\n\n", confirm_msg);
            if !active_names.is_empty() {
                msg.push_str("Active teammates:\n\n");
                for n in &active_names {
                    msg.push_str(&format!("  - {}\n", n));
                }
                msg.push_str("\n");
            }
            msg.push_str("Press Enter to confirm or Esc to cancel.");

            self.append_assistant_text(&msg);
            self.push_log_no_agent(
                LogLevel::Info,
                "forcecleanup confirmation required (modal)".to_string(),
            );
            self.status = crate::status_text::FORCECLEANUP_CONFIRM.to_string();
            return std::ops::ControlFlow::Break(());
        }

        // If confirmed, perform the force cleanup
        let team_opt = self.session.active_team.clone();
        if let Some(team) = team_opt {
            let working_dir = self.cwd_path.clone();
            let team_name = team.name.clone();
            // Nothing of a finalising job may write into the
            // directory while it is removed (ENOTEMPTY).
            self.stop_swarm_autocomplete(&team_name).await;
            self.cancel_team_leader(&team_name).await;
            match TeamStore::load_by_name(&team_name, &working_dir) {
                Ok(mut store) => {
                    // Attempt shutdown of active teammate sessions first.
                    //
                    // This used to fire-and-forget a `tokio::spawn`
                    // of `spawn_teammate(.., "shutdown", ..)`, which
                    // does not shut a teammate down at all: it
                    // starts a NEW agent loop with the prompt
                    // "shutdown" (one wasted LLM turn), reloads and
                    // re-saves `config.json`, and re-creates the
                    // companion lock file inside the team directory
                    // while `remove_dir_all` below was deleting that
                    // same tree. The racing writes made the removal
                    // fail with ENOTEMPTY and left the team
                    // directory behind (CI flake in
                    // `team_forcecleanup_deactivates_persisted_members`).
                    // The unified immediate-shutdown path is awaited
                    // here instead: every write into the directory is
                    // serialised before it is removed, any live
                    // agent/poll loop is aborted so it cannot recreate
                    // the tree after removal, and the member is marked
                    // Stopped on disk.
                    let manager = self.session_processor.team_managers.get(&team_name);
                    let mut deactivated: Vec<String> = Vec::new();
                    for m in &mut store.config.members {
                        if m.status != MemberStatus::Stopped {
                            if let Some(tm) = manager.as_ref() {
                                let agent_id = m.agent_id.clone();
                                // The directory removal below is the authoritative
                                // teardown, and a member with no live handle is
                                // still marked Stopped on disk by the call.
                                // INTENTIONAL: fallible best-effort shutdown
                                let _ = tm.shutdown_teammate(&agent_id, false).await;
                            }
                            let desc = format!("{} ({})", m.name, m.agent_id);
                            m.status = MemberStatus::Stopped;
                            deactivated.push(desc);
                        }
                    }
                    // Persist best-effort
                    if let Err(e) = store.save() {
                        self.push_log_no_agent(
                            LogLevel::Warn,
                            format!(
                                "Failed to persist team member status before force cleanup: {}",
                                e
                            ),
                        );
                    }

                    // Remove directory
                    let removed = std::fs::remove_dir_all(&store.dir).is_ok();

                    // Update TUI state
                    self.forget_removed_team(&team_name, Some(&store.dir));

                    if !deactivated.is_empty() {
                        self.push_log_no_agent(
                            LogLevel::Info,
                            format!("Deactivated teammates: {}", deactivated.join(", ")),
                        );
                    }

                    if removed {
                        self.push_log_no_agent(
                            LogLevel::Info,
                            format!("[clr]  Team '{team_name}' force cleaned up"),
                        );
                        let mut msg = format!(
                            "From: /team forcecleanup\nTeam '{team_name}' force cleaned up. The following teammate(s) were deactivated and removed:\n\n"
                        );
                        for d in &deactivated {
                            msg.push_str(&format!("  - {}\n", d));
                        }
                        self.append_assistant_text(&msg);
                    } else {
                        self.push_log_no_agent(
                            LogLevel::Warn,
                            format!("Team '{team_name}' state cleared (dir not found)"),
                        );
                        let mut msg = format!(
                            "From: /team forcecleanup\nTeam '{team_name}' state cleared. The following teammate(s) were deactivated:\n\n"
                        );
                        for d in &deactivated {
                            msg.push_str(&format!("  - {}\n", d));
                        }
                        self.append_assistant_text(&msg);
                    }

                    self.status = crate::status_text::TEAM_FORCE_CLEANED_UP.to_string();
                }
                Err(e) => {
                    self.status = crate::status_text::team_force_cleanup_failed(&e);
                    self.push_log_no_agent(
                        LogLevel::Error,
                        format!("forcecleanup failed for '{}': {}", team_name, e),
                    );
                }
            }
        } else {
            self.status = crate::status_text::NO_TEAM_TO_CLEAN_UP.to_string();
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team approve`, `/team reject` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    fn team_approve(&mut self, sub: &str, rest: &str) -> std::ops::ControlFlow<()> {
        let approve = sub == "approve";
        let (who, feedback) = rest
            .split_once(char::is_whitespace)
            .map_or((rest.trim(), ""), |(n, f)| (n.trim(), f.trim()));
        if who.is_empty() {
            self.status = format!(
                "Usage: /team {sub} <teammate-name>{}{}",
                if approve { "" } else { " <feedback>" },
                ""
            );
            return std::ops::ControlFlow::Break(());
        }
        if !approve && feedback.is_empty() {
            // The tool refuses a rejection without feedback, so
            // the surface refuses it before the round trip.
            self.status = "Usage: /team reject <teammate-name> <feedback>".to_string();
            return std::ops::ControlFlow::Break(());
        }
        let Some(_team) = self.session.active_team.clone() else {
            self.status = crate::status_text::NO_ACTIVE_TEAM.to_string();
            return std::ops::ControlFlow::Break(());
        };
        let member = self
            .session
            .team_members
            .iter()
            .find(|m| m.name == who || m.agent_id == who)
            .cloned();
        let Some(member) = member else {
            self.status = format!("team {sub}: no teammate named '{who}'");
            return std::ops::ControlFlow::Break(());
        };
        if member.status != MemberStatus::PlanPending {
            self.status = format!(
                "team {sub}: {} ({}) is {} - a plan verdict needs a teammate in plan_pending",
                member.name,
                member.agent_id,
                member.status.display_label()
            );
            return std::ops::ControlFlow::Break(());
        }
        let verdict = if approve { "approved" } else { "rejected" };
        let summary = if feedback.is_empty() {
            format!("Plan {verdict}.")
        } else {
            feedback.to_string()
        };
        match self.submit_plan_verdict(&member.agent_id, approve, &summary) {
            Ok(()) => {
                self.append_assistant_text(&format!(
                                    "From: /team {sub}\nPlan for **{}** ({}) {verdict}.\n\n{}",
                                    member.name,
                                    member.agent_id,
                                    if approve {
                                        "The teammate exits plan_pending and begins implementation."
                                            .to_string()
                                    } else {
                                        format!("Feedback sent: {summary}\n\nThe teammate stays in plan_pending and must resubmit with `team_submit_plan`.")
                                    }
                                ));
                self.status = format!("team: {sub} {}", member.name);
            }
            Err(e) => {
                self.append_assistant_text(&format!(
                    "From: /team {sub}\nFailed to record the verdict for **{}**: {e}",
                    member.name
                ));
                self.status = format!("team {sub} failed: {e}");
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Run the `/team focus` sub-command.
    ///
    /// Returns `Break` where the arm returns early, so `slash_team`
    /// forwards it to the dispatcher exactly as before.
    fn team_focus(&mut self, rest: &str) -> std::ops::ControlFlow<()> {
        if self.session.active_team.is_none() {
            self.status = crate::status_text::NO_ACTIVE_TEAM.to_string();
            return std::ops::ControlFlow::Break(());
        }
        if rest.is_empty() {
            // No arg -> clear focus
            self.session.focused_teammate = None;
            self.output_view = None;
            self.append_assistant_text(
                "From: /team focus\nTeammate focus cleared. Input returns to lead session.",
            );
            self.status = crate::status_text::TEAM_FOCUS_CLEARED.to_string();
        } else {
            match self.focus_teammate_by_name(rest) {
                Ok(()) => {
                    let name = self
                        .session
                        .focused_teammate
                        .as_ref()
                        .and_then(|(_, id)| {
                            self.session.team_members.iter().find(|m| m.agent_id == *id)
                        })
                        .map(|m| m.name.clone())
                        .unwrap_or_default();
                    self.append_assistant_text(&format!(
                                        "From: /team focus\nFocused on **{}**. Messages will be routed to this teammate.\n\nUse `/team focus` (no args) or Alt+Up/Down to change focus.\nPress Esc to close the output view.",
                                        name
                                    ));
                }
                Err(e) => {
                    self.append_assistant_text(&format!(
                        "From: /team focus\n{e}\n\nAvailable teammates: {}",
                        self.session
                            .team_members
                            .iter()
                            .map(|m| m.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    self.status = crate::status_text::team_focus_failed(&e);
                }
            }
        }
        std::ops::ControlFlow::Continue(())
    }
}
