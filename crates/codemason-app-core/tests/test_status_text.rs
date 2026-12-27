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
