//! Branch coverage for the activity-event types: the derived-status mapping,
//! the `EventKind` serde discriminators, and the serde round trips of
//! `RunStatus`, `TerminationReason` and `BoundaryTarget` (maka FR-003).

use codemason_types::activity::{
    BoundaryTarget, EventKind, LIFECYCLE_RESUMED, RunStatus, TerminationReason,
};

#[test]
fn derived_status_maps_completed_interrupted_and_aborted() {
    assert_eq!(
        TerminationReason::Completed.derived_status(),
        RunStatus::Completed
    );
    assert_eq!(
        TerminationReason::Interrupted.derived_status(),
        RunStatus::Interrupted
    );
    assert_eq!(
        TerminationReason::Aborted.derived_status(),
        RunStatus::Interrupted
    );
}

#[test]
fn event_kind_discriminators_are_the_serde_tags() {
    assert_eq!(EventKind::tool_call_discriminator(), "tool_call");
    assert_eq!(EventKind::tool_result_discriminator(), "tool_result");
    assert_eq!(EventKind::checkpoint_discriminator(), "checkpoint");
    assert_eq!(EventKind::termination_discriminator(), "termination");
    assert_eq!(EventKind::lifecycle_resumed_discriminator(), "lifecycle");

    // Each discriminator must match the actual `kind` tag serde emits.
    let tag_of = |kind: &EventKind| {
        serde_json::to_value(kind)
            .expect("serialize")
            .get("kind")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    assert_eq!(
        tag_of(&EventKind::ToolCall {
            tool_call_id: "c".into(),
            tool: "read".into(),
            args: "{}".into(),
        }),
        Some(EventKind::tool_call_discriminator().to_string())
    );
    assert_eq!(
        tag_of(&EventKind::ToolResult {
            tool_call_id: "c".into(),
            tool: "read".into(),
            success: true,
            content: "x".into(),
        }),
        Some(EventKind::tool_result_discriminator().to_string())
    );
    assert_eq!(
        tag_of(&EventKind::Checkpoint {
            name: "cp".into(),
            seq: 1,
        }),
        Some(EventKind::checkpoint_discriminator().to_string())
    );
    assert_eq!(
        tag_of(&EventKind::Termination {
            reason: TerminationReason::Completed,
            seq: 1,
        }),
        Some(EventKind::termination_discriminator().to_string())
    );
    assert_eq!(
        tag_of(&EventKind::Lifecycle {
            event: LIFECYCLE_RESUMED.into(),
        }),
        Some(EventKind::lifecycle_resumed_discriminator().to_string())
    );
}

#[test]
fn run_status_serializes_every_variant() {
    for (status, label) in [
        (RunStatus::Active, "active"),
        (RunStatus::Interrupted, "interrupted"),
        (RunStatus::Completed, "completed"),
        (RunStatus::Unrecoverable, "unrecoverable"),
        (RunStatus::Rebuilding, "rebuilding"),
        (RunStatus::RolledBack, "rolled_back"),
    ] {
        assert_eq!(
            serde_json::to_string(&status).expect("serialize"),
            format!("\"{label}\"")
        );
    }
}

#[test]
fn termination_reason_roundtrips_snake_case() {
    for (reason, label) in [
        (TerminationReason::Completed, "completed"),
        (TerminationReason::Interrupted, "interrupted"),
        (TerminationReason::Aborted, "aborted"),
    ] {
        let json = serde_json::to_string(&reason).expect("serialize");
        assert_eq!(json, format!("\"{label}\""));
        let back: TerminationReason = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, reason);
    }
}

#[test]
fn boundary_target_other_roundtrips_its_payload() {
    let boundary = BoundaryTarget::Other("named-edge".into());
    let json = serde_json::to_string(&boundary).expect("serialize");
    let back: BoundaryTarget = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, boundary);
    // Every non-payload variant is a bare snake_case string.
    for (target, label) in [
        (BoundaryTarget::FileSystem, "file_system"),
        (BoundaryTarget::Shell, "shell"),
        (BoundaryTarget::Network, "network"),
        (BoundaryTarget::Mcp, "mcp"),
    ] {
        assert_eq!(
            serde_json::to_string(&target).expect("serialize"),
            format!("\"{label}\"")
        );
    }
}
