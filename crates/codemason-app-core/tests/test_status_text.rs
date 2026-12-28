//! The exact wording of the texts in `codemason_app_core::status_text`. The
//! other tests compare against the module, so only this file spells them out.

use codemason_app_core::status_text::*;

#[test]
fn test_status_text_constants() {
    assert_eq!(READY, "ready");
    assert_eq!(NO_ACTIVE_SESSION, "[warn] No active session");
    assert_eq!(ROLLBACK_DECLINED, "rollback declined - changes kept");
    assert_eq!(FORCECLEANUP_CANCELLED, "forcecleanup cancelled");
    assert_eq!(ROUTER_SAVE_CANCELLED, "Router save cancelled");
    assert_eq!(CONFIG_LIST_CANCELLED, "config list: cancelled");
    assert_eq!(
        SWARM_NEEDS_MODEL,
        "[warn] /swarm requires a configured model - use /model"
    );
    assert_eq!(
        RESEARCH_CARD_NO_COMMAND,
        "research: the card has no /research command to run"
    );
    assert_eq!(RESEARCH_ELSEWHERE, "belongs to another project");
    assert_eq!(FOLDER_MISSING, "it does not exist");
    assert_eq!(REVIEW_PREFIX, "review: ");
}

#[test]
fn test_status_text_switches() {
    assert_eq!(yolo_mode(true), "YOLO mode enabled");
    assert_eq!(yolo_mode(false), "YOLO mode disabled");
    assert_eq!(edit_log(true), "Edit log enabled");
    assert_eq!(edit_log(false), "Edit log disabled");
    assert_eq!(gcf_encoding(true), "GCF encoding enabled");
    assert_eq!(gcf_encoding(false), "GCF encoding disabled");
}

#[test]
fn test_status_text_prune_and_project() {
    assert_eq!(db_pruned(3), "db: pruned 3");
    assert_eq!(compact_pruned(2), "compact: pruned 2");
    assert_eq!(
        project_saved("demo", "Global (local)", "Global"),
        "demo: backend Global (local), model Global"
    );
}

#[test]
fn test_status_text_research_and_folder() {
    assert_eq!(
        research_elsewhere("topic-a"),
        "research: 'topic-a' belongs to another project; open that project to do this"
    );
    assert_eq!(
        cannot_open_folder(std::path::Path::new("gone"), FOLDER_MISSING),
        "Could not open the folder gone: it does not exist"
    );
}

#[test]
fn test_status_text_requests_and_messages() {
    assert_eq!(review("request"), "review: request");
    assert_eq!(message_sent("writer"), "message sent to writer");
    assert_eq!(
        autofix_on("PR #7", " Note."),
        "Auto-fix on for PR #7. Note."
    );
    assert_eq!(
        automerge_on("PR #7", " Note."),
        "Auto-merge on for PR #7: it is merged once checks are green, it has no \
         conflicts and every review thread is resolved. Note."
    );
}

#[test]
fn test_status_text_run_constants() {
    assert_eq!(PROCESSING, "processing");
    assert_eq!(AUTOPILOT, " autopilot");
    assert_eq!(AUTOPILOT_TIME_LIMIT, "autopilot: time limit reached");
    assert_eq!(
        NO_PROVIDER,
        "[!] No provider configured - use /provider to set up"
    );
    assert_eq!(SWARM_CANCELLED, "swarm: cancelled");
    assert_eq!(
        SWARM_ALREADY_ACTIVE,
        "[warn] A swarm is already active - use /swarm cancel first"
    );
    assert_eq!(SWARM_DECOMPOSING, "[wait] swarm: decomposing goal...");
    assert_eq!(RESEARCH_HELP, "research: help");
    assert_eq!(SERVICE_NOT_STARTED, "failed to start");
}

#[test]
fn test_status_text_team_constants() {
    assert_eq!(TEAM_HELP, "team: help");
    assert_eq!(TEAM_STATUS, "team: status");
    assert_eq!(TEAM_SHOW_ALL, "team: show all");
    assert_eq!(TEAM_CLOSED, "team closed");
    assert_eq!(TEAM_DELETED, "team deleted");
    assert_eq!(TEAM_CLEANED_UP, "team cleaned up");
    assert_eq!(TEAM_TASKS_CLEARED, "team tasks cleared");
    assert_eq!(TEAM_FOCUS_CLEARED, "team: focus cleared");
    assert_eq!(NO_ACTIVE_TEAM, "No active team");
    assert_eq!(NO_TEAM_FOR_TASKS, "no active team");
    assert_eq!(NO_TEAM_TO_CLOSE, "No active team to close");
    assert_eq!(NO_TEAM_TO_CLEAN_UP, "No active team to clean up");
    assert_eq!(TEAM_CREATE_USAGE, "Usage: /team create <blueprint> [name]");
    assert_eq!(TEAM_DELETE_USAGE, "Usage: /team delete <name> [--force]");
    assert_eq!(
        TEAM_MESSAGE_USAGE,
        "Usage: /team message <teammate-name> <text>"
    );
    assert_eq!(TEAM_LOAD_FAILED, "Failed to load team");
    assert_eq!(
        TEAMMATE_TEAM_ENDED,
        "[error] this teammate's team has ended"
    );
}

#[test]
fn test_status_text_agents_hooks_and_services() {
    assert_eq!(
        hook_warning("Write", "short"),
        "hook warning: Write - short"
    );
    assert_eq!(tool_flagged("Bash"), "[warn] Bash flagged");
    assert_eq!(agent_prompt_failed("gone"), "[error] gone");
    assert_eq!(
        leader_still_starting("boss"),
        "[warn] boss is still starting; send again in a moment"
    );
    assert_eq!(sent_to("boss"), "sent to boss");
    assert_eq!(
        service_not_started("ollama serve"),
        "ollama serve failed to start"
    );
}

#[test]
fn test_status_text_research_commands() {
    assert_eq!(research_viewing("a"), "research: viewing a");
    assert_eq!(research_listing(false), "research: listing items...");
    assert_eq!(
        research_listing(true),
        "research: listing items (including archived)..."
    );
    assert_eq!(research_opening("a"), "research: opening 'a'...");
    assert_eq!(research_showing("a"), "research: showing 'a'...");
    assert_eq!(research_archiving("a"), "research: archiving 'a'...");
}

#[test]
fn test_status_text_spec() {
    let path = std::path::Path::new("gone");
    assert_eq!(spec_failed("why"), "spec: why");
    assert_eq!(spec_usage("jtbd"), "Usage: /spec jtbd - try /spec help");
    assert_eq!(spec_invalid_id("a!"), "spec: invalid spec ID: a!");
    assert_eq!(spec_missing("a", path), "spec `a` not found at gone");
    assert_eq!(spec_md_empty(path), "SPEC.md is empty: gone");
    assert_eq!(spec_jtbd_exists("a"), "spec jtbd: a already has JTBD.md");
    assert_eq!(spec_agent_not_found("b"), "spec: agent 'b' not found");
    assert_eq!(spec_deferred("/spec impl"), "spec: /spec impl deferred");
    assert_eq!(specs_listed(2), "spec: 2 spec(s) listed");
    assert_eq!(
        spec_implementing("a", 2, 3),
        "spec: implementing a - task 2/3"
    );
    assert_eq!(
        spec_implementing_parallel("a", 1, 2, 3),
        "spec: implementing a - tasks 1-2/3 in parallel"
    );
    assert_eq!(spec_implemented("a"), "spec: a implemented");
    assert_eq!(
        spec_status_update_failed("a"),
        "spec: a status update failed"
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_jtbd_status("a"),
        "spec jtbd: a"
    );
}

#[test]
fn test_status_text_team() {
    assert_eq!(team_created("a"), "team: a");
    assert_eq!(team_show("a"), "team: show a");
    assert_eq!(team_load_failed("why"), "Failed to load team: why");
    assert_eq!(team_delete_refused("a", "why"), "team delete a: why");
    assert_eq!(
        team_members_active(2),
        "2 teammate(s) still active - shut them down first"
    );
    assert_eq!(
        team_unknown_command("x"),
        "Unknown /team subcommand 'x'. Usage: /team [help|status|show|create|close|delete|message|tasks|clear|cleanup|focus|approve|reject|test]"
    );
    assert_eq!(teammate_not_found("a"), "Teammate 'a' not found");
    assert_eq!(team_focused("a"), "team: focused -> a");
    assert_eq!(team_focus_failed("why"), "team focus: why");
    assert_eq!(no_teammate_matching("a"), "No teammate matching 'a'");
    assert_eq!(ambiguous_teammate(&["a", "b"]), "Ambiguous: matches a, b");
}

#[test]
fn test_status_text_spec_constants() {
    assert_eq!(SPEC_HELP, "spec: help");
    assert_eq!(SPEC_DEACTIVATED, "spec: deactivated");
    assert_eq!(NO_ACTIVE_SPEC, "spec: no active spec");
    assert_eq!(SPEC_REVERSE_USAGE, "spec: reverse usage");
    assert_eq!(SPEC_GOVCREATE_USAGE, "spec: govcreate usage");
    assert_eq!(SPEC_GOVCREATE_NO_MODEL, "spec govcreate: no model");
    assert_eq!(SPEC_VALIDATION_COMPLETE, "spec: validation complete");
    assert_eq!(SPEC_SEARCH_COMPLETE, "spec: search complete");
    assert_eq!(SPEC_STATUS_UPDATED, "spec: status updated");
    assert_eq!(SPEC_TASK_COMPLETE, "spec: task complete");
    assert_eq!(SPEC_COVERAGE_COMPLETE, "spec: coverage complete");
    assert_eq!(
        SPEC_CHECKLIST_NO_NAME,
        "spec: checklist focus has no usable name"
    );
}

#[test]
fn test_status_text_team_and_queue_constants() {
    assert_eq!(FORCECLEANUP_CONFIRM, "forcecleanup confirmation required");
    assert_eq!(TEAM_FORCE_CLEANED_UP, "team force cleaned up");
    assert_eq!(TEAM_CREATE_FAILED, "Failed to create team");
    assert_eq!(MESSAGE_SEND_FAILED, "Failed to send message");
    assert_eq!(INBOX_HELP, "inbox: help");
    assert_eq!(INBOX_LIST, "inbox: list");
    assert_eq!(INBOX_CLEARED, "inbox: cleared");
    assert_eq!(QUEUE_CLEARED, "queue: cleared");
    assert_eq!(QUEUE_NEXT_EMPTY, "queue: next empty");
    assert_eq!(LOOP_HELP, "loop: help");
    assert_eq!(LOOP_INVALID_ARGUMENT, "loop: invalid argument");
}

#[test]
fn test_status_text_command_constants() {
    assert_eq!(CONFIG_HELP, "config: help");
    assert_eq!(CONFIG_SHOW, "config: show");
    assert_eq!(CONFIG_LIST_EMPTY, "config: list empty");
    assert_eq!(CONFIG_USAGE, "config: usage");
    assert_eq!(
        NO_MODEL_SELECTED,
        "[warn] No model selected - use /model to choose"
    );
    assert_eq!(NO_ACTIVE_MODEL, "[warn] No active model selected");
    assert_eq!(MODEL_HELP, "model: help");
    assert_eq!(MODEL_USAGE, "Usage: /model [show]");
    assert_eq!(ACTIVE_MODEL_METADATA, "active model metadata");
    assert_eq!(PROVIDER_HELP, "provider: help");
    assert_eq!(PROVIDER_USAGE, "provider: usage");
    assert_eq!(CANCEL_HELP, "cancel: help");
    assert_eq!(
        CANCEL_NEEDS_ID,
        "[warn] Please provide a task ID prefix: /cancel <id>"
    );
    assert_eq!(UPDATE_HELP, "update: help");
    assert_eq!(DOCTOR_HELP, "doctor: help");
    assert_eq!(GITHUB_HELP, "github: help");
    assert_eq!(GITLAB_HELP, "gitlab: help");
}

#[test]
fn test_status_text_spec_commands() {
    assert_eq!(
        spec_unknown_command("x"),
        "Unknown /spec subcommand: x. Try /spec help"
    );
    assert_eq!(spec_flag_needs_value("--a"), "--a needs a value");
    assert_eq!(spec_unknown_argument("x"), "unknown argument 'x'");
    assert_eq!(spec_unknown_task_status("x"), "unknown task status 'x'");
    assert_eq!(spec_task_not_found("T-1", "a"), "task T-1 not found in a");
    assert_eq!(spec_activated("a"), "spec: a activated");
    assert_eq!(spec_deleted("a"), "spec: deleted specs/a");
    assert_eq!(spec_not_found("a"), "spec: spec a not found");
    assert_eq!(spec_already("a", "verified"), "spec: a is verified");
    assert_eq!(
        spec_waits_for_checklists("a", 2),
        "spec: a waits for 2 checklist item(s)"
    );
    assert_eq!(spec_dry_run_complete("a"), "spec: a dry-run complete");
    assert_eq!(spec_plan_empty("a"), "spec: PLAN.md is empty for a");
    assert_eq!(spec_no_tasks("a"), "spec: no tasks found in PLAN.md for a");
    assert_eq!(
        spec_tasks_written("a", 2),
        "spec: wrote specs/a/TASKS.md (2 tasks)"
    );
    assert_eq!(
        spec_tasks_written_quickstart_kept("a", 2),
        "spec: wrote specs/a/TASKS.md (2 tasks); kept the plan's quickstart.md"
    );
    assert_eq!(spec_analysed("a", 2), "spec: a analysed, 2 finding(s)");
    assert_eq!(spec_converging("a"), "spec: converging a");
    assert_eq!(spec_writing_checklist("a"), "spec: writing checklist for a");
}

#[test]
fn test_status_text_team_inbox_and_queue() {
    assert_eq!(team_create_failed("why"), "Failed to create team: why");
    assert_eq!(
        blueprint_not_installed("b"),
        "blueprint 'b' is not installed"
    );
    assert_eq!(message_send_failed("why"), "Failed to send message: why");
    assert_eq!(inbox_marked("claimed"), "inbox: claimed");
    assert_eq!(inbox_usage("claimed"), "inbox: claimed usage");
    assert_eq!(queue_listed("2 entries"), "queue: 2 entries");
    assert_eq!(no_task_matching("a"), "No task matching 'a'");
    assert_eq!(
        codemason_agent::tool::team_create::NO_TEAMMATE_SPAWNED,
        "spawn-prompts.json lists teammates but none was spawned"
    );
}

#[test]
fn test_status_text_from_the_specs_crate() {
    assert_eq!(
        codemason_specs::manager::read_failed("a", &"why"),
        "failed to read a: why"
    );
    assert_eq!(
        codemason_specs::manager::unknown_status("x"),
        "unknown status 'x'"
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_create_status("a"),
        "spec: writing specs/a/SPEC.md + specs/a/PLAN.md + specs/a/TESTPLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_specify_status("a"),
        "spec: writing specs/a/SPEC.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_plan_status("a"),
        "spec: writing specs/a/PLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_add_status("a"),
        "spec: updating specs/a/SPEC.md + specs/a/PLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_update_status("a"),
        "spec: updating specs/a/PLAN.md + specs/a/TESTPLAN.md..."
    );
    assert_eq!(
        codemason_specs::SpecCommand::build_feedback_status("a"),
        "spec: appending feedback to specs/a/FEEDBACK.md..."
    );
}

/// The texts of `codemason_agent::team` that a status of the app shows.
#[test]
fn test_status_text_from_the_team_module() {
    use codemason_agent::team::{
        MemberStatus, cleanup_refusal, teammate_exited, validate_team_name,
    };
    assert_eq!(teammate_exited("a"), "teammate a has exited");
    assert_eq!(
        cleanup_refusal("t", [("worker", MemberStatus::Working)]).as_deref(),
        Some(
            "Cannot clean up team 't': 1 teammate(s) are still live or shutting down: \
             worker [working].\nShut them down with team_shutdown_teammate on each, then \
             retry; `/team forcecleanup` deactivates and removes them regardless."
        )
    );
    assert_eq!(
        validate_team_name("..")
            .expect_err("an invalid name")
            .to_string(),
        "invalid team name \"..\": a team name must match ^[a-z0-9][a-z0-9-]{0,63}$ \
         (lowercase alphanumerics and hyphens only, starting with an alphanumeric, \
         at most 64 characters)"
    );
}

/// The texts for a spec run that waits, and for autopilot at a full window.
#[test]
fn test_status_text_paused_and_cut_off_runs() {
    use codemason_agent::event::CutOff;
    assert_eq!(AUTOPILOT_WINDOW_FULL, "autopilot: context window is full");
    assert_eq!(
        QUEUE_NEXT_WAITS_FOR_SPEC,
        "queue: Auto-fix waits until the paused spec run goes on"
    );
    assert_eq!(
        QUEUE_NEXT_KEEPS_SPEC_TURN,
        "queue: only Auto-fix wake-ups are waiting - the spec run goes on"
    );
    assert_eq!(SPEC_RUN_GOES_ON, "Send a prompt to continue the run.");
    assert_eq!(spec_run_paused(&[]), "[warn] Paused: ");
    assert_eq!(
        spec_run_paused(&["T-001", "T-002"]),
        "[warn] Paused at **T-001, T-002**: "
    );
    assert_eq!(
        spec_run_stops_at("T-002"),
        "**T-002** is marked as blocked, so the run stops after your next prompt."
    );
    for (cause, text) in [
        (CutOff::StepLimit, "the turn reached its limit of steps"),
        (CutOff::ReplyLength, "the reply was cut off"),
        (CutOff::ContextWindow, "the model's context window is full"),
        (CutOff::Blocked, "the reply was blocked or refused"),
    ] {
        assert_eq!(spec_run_cut_off(cause), text);
    }
}
