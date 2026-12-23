//! Tests for the dockable pane layout model (`codemason_gui::dock`).
//!
//! Every file the tests write lives under `target/temp/` resolved from
//! `CARGO_MANIFEST_DIR`, so a run leaves the working tree untouched.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use craft_ui::docking::PanelState;

use codemason_gui::dock::{
    HiddenPanes, PaneId, default_layout, fit_prompt, load_layout, pin_left_tabs, save_layout,
    sync_visibility, toggle_pane,
};
use craft_ui::docking::Node;
use craft_ui::layout::{SplitAxis, SplitSize};

/// The size of the split whose second child is the prompt pane.
fn prompt_split_size(node: &Node<PaneId>) -> Option<SplitSize> {
    match node {
        Node::Split {
            size,
            first,
            second,
            ..
        } => match &**second {
            Node::Tabs { panels, .. } if panels == &[PaneId::Prompt] => Some(*size),
            _ => prompt_split_size(first).or_else(|| prompt_split_size(second)),
        },
        _ => None,
    }
}

/// A fresh per-test scratch directory under the workspace `target/temp/`.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/codemason-gui-test-dock")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

#[test]
fn test_dock_default_layout_contains_messages_and_prompt() {
    let layout = default_layout();
    assert!(layout.validate().is_ok(), "default layout must validate");
    assert!(layout.contains(&PaneId::Messages));
    assert!(layout.contains(&PaneId::Prompt));
}

#[test]
fn test_dock_fit_prompt_sets_the_prompt_split_from_its_bottom() {
    let mut layout = default_layout();

    assert!(
        fit_prompt(&mut layout, 37.0),
        "a new height changes the split"
    );
    let root = layout.root.as_ref().expect("default layout has a root");
    assert_eq!(prompt_split_size(root), Some(SplitSize::FixedSecond(37.0)));
    assert!(
        !fit_prompt(&mut layout, 37.2),
        "a sub-point change leaves the split alone"
    );
    assert!(!fit_prompt(&mut layout, 0.0), "a zero height is ignored");
    assert!(
        layout.validate().is_ok(),
        "the fitted layout still validates"
    );
}

#[test]
fn test_dock_toggle_log_twice_restores_layout() {
    let mut layout = default_layout();
    let mut hidden = HiddenPanes::new();
    let before = layout.location(&PaneId::Log).expect("log is docked");

    toggle_pane(&mut layout, &mut hidden, PaneId::Log).expect("hide log");
    assert!(!layout.contains(&PaneId::Log), "first toggle hides the log");

    toggle_pane(&mut layout, &mut hidden, PaneId::Log).expect("show log");
    let after = layout.location(&PaneId::Log).expect("log is docked again");
    assert_eq!(before, after);
    assert_eq!(
        layout.panel_state(&PaneId::Log),
        PanelState::Front,
        "a pane shown again is its group's active tab"
    );
}

#[test]
fn test_dock_layout_roundtrips_json() {
    let path = scratch_dir("roundtrip").join("gui-layout.json");
    let layout = default_layout();
    save_layout(&path, &layout).expect("save layout");
    assert_eq!(load_layout(&path), layout);
}

#[test]
fn test_dock_load_layout_invalid_file_falls_back_to_default() {
    let dir = scratch_dir("invalid");
    let path = dir.join("gui-layout.json");
    std::fs::write(&path, "{ not json").expect("write invalid file");
    assert_eq!(load_layout(&path), default_layout());
    assert_eq!(load_layout(&dir.join("missing.json")), default_layout());
}

#[test]
fn test_dock_sync_visibility_hides_and_restores_in_place() {
    let mut layout = default_layout();
    let mut hidden = HiddenPanes::new();
    let before = layout.location(&PaneId::Diff).expect("diff is docked");

    let changed =
        sync_visibility(&mut layout, &mut hidden, |pane| pane != PaneId::Diff).expect("hide diff");
    assert!(changed);
    assert!(!layout.contains(&PaneId::Diff));
    let unchanged = sync_visibility(&mut layout, &mut hidden, |pane| pane != PaneId::Diff)
        .expect("nothing to do");
    assert!(!unchanged, "a synced layout is left alone");

    sync_visibility(&mut layout, &mut hidden, |_| true).expect("show diff");
    assert_eq!(
        layout.location(&PaneId::Diff).expect("docked again"),
        before
    );
    assert_eq!(
        layout.panel_state(&PaneId::Diff),
        PanelState::Front,
        "a pane shown again is its group's active tab"
    );
}

/// The panels of the tab group that holds `pane`, in tab order.
fn group_of(node: &Node<PaneId>, pane: PaneId) -> Option<Vec<PaneId>> {
    match node {
        Node::Tabs { panels, .. } if panels.contains(&pane) => Some(panels.clone()),
        Node::Split { first, second, .. } => {
            group_of(first, pane).or_else(|| group_of(second, pane))
        }
        _ => None,
    }
}

/// The default layout with the Context tab moved to the right column, as
/// layouts were saved before it was pinned.
fn old_layout() -> craft_ui::docking::Layout<PaneId> {
    let mut layout = default_layout();
    layout
        .apply(craft_ui::docking::Action::Move {
            panel: PaneId::Context,
            anchor: PaneId::Queue,
            placement: craft_ui::docking::Placement::Tab { before: None },
        })
        .expect("move Context to the right column");
    layout
        .apply(craft_ui::docking::Action::Activate {
            panel: PaneId::Queue,
        })
        .expect("front the right column's first tab");
    layout
}

#[test]
fn test_dock_context_tab_is_pinned_beside_sessions_by_default() {
    let layout = default_layout();
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Sessions),
        Some(vec![
            PaneId::Sessions,
            PaneId::Context,
            PaneId::Autofix,
            PaneId::Log,
            PaneId::Tasks,
            PaneId::Memory,
        ])
    );
    for pane in PaneId::LEFT_TABS {
        let permissions = pane.permissions();
        assert!(
            !permissions.closable && !permissions.movable && !permissions.floatable,
            "{pane:?} is a fixed tab"
        );
        assert!(permissions.accepts_tabs, "{pane:?} takes tabs");
    }
}

#[test]
fn test_dock_fixed_tabs_are_left_tabs_only() {
    for pane in PaneId::ALL {
        assert_eq!(pane.is_left_tab(), PaneId::LEFT_TABS.contains(&pane));
    }
    assert!(!PaneId::Sessions.is_left_tab(), "the sidebar is not one");
}

#[test]
fn test_dock_log_and_tasks_leave_the_right_column() {
    let layout = default_layout();
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Queue),
        Some(vec![PaneId::Queue, PaneId::Diff, PaneId::Workflow])
    );
    for pane in [PaneId::Log, PaneId::Tasks] {
        assert_eq!(
            group_of(root, PaneId::Sessions).filter(|group| group.contains(&pane)),
            group_of(root, PaneId::Sessions),
            "{pane:?} is in the sidebar's group"
        );
        assert!(
            !group_of(root, PaneId::Queue)
                .expect("right group")
                .contains(&pane),
            "{pane:?} left the right column"
        );
    }
}

#[test]
fn test_dock_pin_left_tabs_moves_an_old_layouts_tabs_beside_sessions() {
    let mut layout = old_layout();
    let mut hidden = HiddenPanes::new();
    pin_left_tabs(&mut layout, &mut hidden).expect("pin");
    assert_eq!(layout, default_layout());
    assert_eq!(
        layout.panel_state(&PaneId::Sessions),
        PanelState::Front,
        "pinning does not cover the sidebar"
    );
    // Pinning pinned tabs changes nothing.
    assert!(!pin_left_tabs(&mut layout, &mut hidden).expect("pin again"));
    assert_eq!(layout, default_layout());
}

#[test]
fn test_dock_pin_left_tabs_opens_a_hidden_tab_beside_sessions() {
    let mut layout = old_layout();
    let mut hidden = HiddenPanes::new();
    toggle_pane(&mut layout, &mut hidden, PaneId::Context).expect("hide Context");
    assert!(hidden.contains_key(&PaneId::Context));
    pin_left_tabs(&mut layout, &mut hidden).expect("pin");
    assert!(
        !hidden.contains_key(&PaneId::Context),
        "old place forgotten"
    );
    assert_eq!(layout, default_layout());
}

#[test]
fn test_dock_pin_left_tabs_moves_a_stranded_log_and_tasks() {
    let mut layout = default_layout();
    let mut hidden = HiddenPanes::new();
    // A layout saved when the log and tasks panes lived in the right column.
    for pane in [PaneId::Log, PaneId::Tasks] {
        layout
            .apply(craft_ui::docking::Action::Move {
                panel: pane,
                anchor: PaneId::Queue,
                placement: craft_ui::docking::Placement::Tab { before: None },
            })
            .expect("move to the right column");
    }
    pin_left_tabs(&mut layout, &mut hidden).expect("pin");
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Sessions),
        Some(vec![
            PaneId::Sessions,
            PaneId::Context,
            PaneId::Autofix,
            PaneId::Log,
            PaneId::Tasks,
            PaneId::Memory,
        ]),
        "both are pulled back left, in tab order"
    );
    assert_eq!(
        group_of(root, PaneId::Queue),
        Some(vec![PaneId::Queue, PaneId::Diff, PaneId::Workflow]),
        "the right column keeps only its own panes"
    );
    assert_eq!(
        layout.panel_state(&PaneId::Sessions),
        PanelState::Front,
        "the migration does not drop the user onto another pane"
    );
}

#[test]
fn test_dock_agents_and_teams_panes_are_gone() {
    // Their rows and actions live in the Sessions pane now.
    for pane in PaneId::ALL {
        assert!(
            !matches!(pane.label(), "Teams" | "Active agents"),
            "{pane:?} is still registered"
        );
    }
}

#[test]
fn test_dock_hidden_place_naming_a_removed_pane_still_loads() {
    // A hidden pane's place can name a removed pane as its anchor or as the
    // tab it went before; those references must not reset the saved layout.
    let dir = scratch_dir("removed_pane_refs");
    let path = dir.join("gui-layout.json");
    let mut layout = default_layout();
    layout.root = Some(
        serde_json::from_str(r#"{"Tabs":{"panels":["Diff"],"active":0}}"#).expect("decode root"),
    );
    let layout = serde_json::to_string(&layout).expect("encode layout");
    let hidden = r#"{"Queue":{"floating":null,"anchor":"Profile",
        "placement":{"Tab":{"before":"Profile"}},"size":null,"stack":null}}"#;
    std::fs::write(&path, format!(r#"{{"layout":{layout},"hidden":{hidden}}}"#))
        .expect("write layout");
    let (layout, hidden) = codemason_gui::dock::load_dock(&path);
    let root = layout.root.as_ref().expect("root");
    assert_eq!(group_of(root, PaneId::Diff), Some(vec![PaneId::Diff]));
    let place = hidden
        .get(&PaneId::Queue)
        .expect("Queue keeps its hidden place");
    assert_eq!(place.anchor, None);
    assert!(
        matches!(
            place.placement,
            craft_ui::docking::Placement::Tab { before: None }
        ),
        "{:?}",
        place.placement
    );
}

#[test]
fn test_dock_layout_saved_with_removed_panes_still_loads() {
    let dir = scratch_dir("removed_panes");
    let path = dir.join("gui-layout.json");
    // The default layout as earlier versions saved it, with the Active
    // agents and Teams panes in the right column (Teams in front) and
    // hidden.
    let current = serde_json::to_string(&default_layout()).expect("encode layout");
    let right = r#"{"Tabs":{"panels":["Queue","Diff","Workflow"],"active":0}}"#;
    assert!(current.contains(right), "right column: {current}");
    let old = current.replace(
        right,
        r#"{"Tabs":{"panels":["ActiveAgents","Teams","Queue","Diff"],"active":3}}"#,
    );
    let value = format!(r#"{{"layout":{old},"hidden":{{"Teams":{{"Tab":"x"}}}}}}"#);
    std::fs::write(&path, value).expect("write layout");
    let (layout, _) = codemason_gui::dock::load_dock(&path);
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Queue),
        Some(vec![PaneId::Queue, PaneId::Diff])
    );
    assert_eq!(layout.panel_state(&PaneId::Diff), PanelState::Front);
}

/// A layout file from before the Workflow pane existed: the default layout
/// without it, with the queue hidden.
fn layout_without_workflow(name: &str) -> PathBuf {
    let path = scratch_dir(name).join("gui-layout.json");
    let current = serde_json::to_string(&default_layout()).expect("encode layout");
    let right = r#"{"Tabs":{"panels":["Queue","Diff","Workflow"],"active":0}}"#;
    assert!(current.contains(right), "right column: {current}");
    let old = current.replace(right, r#"{"Tabs":{"panels":["Diff"],"active":0}}"#);
    let hidden = r#"{"Queue":{"floating":null,"anchor":"Diff",
        "placement":{"Tab":{"before":"Diff"}},"size":null,"stack":null}}"#;
    std::fs::write(&path, format!(r#"{{"layout":{old},"hidden":{hidden}}}"#))
        .expect("write layout");
    path
}

#[test]
fn workflow_pane_opens_beside_diff() {
    let mut layout = default_layout();
    let mut hidden = HiddenPanes::new();
    // As at startup: neither the queue nor a run is shown.
    let start = |pane| !matches!(pane, PaneId::Queue | PaneId::Workflow);
    sync_visibility(&mut layout, &mut hidden, start).expect("hide");
    assert!(!layout.contains(&PaneId::Workflow));

    sync_visibility(&mut layout, &mut hidden, |pane| pane != PaneId::Queue).expect("open");
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Diff),
        Some(vec![PaneId::Diff, PaneId::Workflow])
    );
    assert_eq!(layout.panel_state(&PaneId::Workflow), PanelState::Front);
    let permissions = PaneId::Workflow.permissions();
    assert!(permissions.closable && permissions.movable && permissions.floatable);
}

#[test]
fn workflow_pane_reopens_where_it_was() {
    let mut layout = default_layout();
    layout
        .apply(craft_ui::docking::Action::Move {
            panel: PaneId::Workflow,
            anchor: PaneId::Messages,
            placement: craft_ui::docking::Placement::Split(craft_ui::docking::Zone::Bottom),
        })
        .expect("move below the transcript");
    let before = layout.location(&PaneId::Workflow).expect("docked");
    let mut hidden = HiddenPanes::new();
    sync_visibility(&mut layout, &mut hidden, |pane| pane != PaneId::Workflow).expect("hide");

    // Also after a restart.
    let path = scratch_dir("workflow_reopens").join("gui-layout.json");
    codemason_gui::dock::save_dock(&path, &layout, &hidden).expect("save");
    let (mut layout, mut hidden) = codemason_gui::dock::load_dock(&path);
    sync_visibility(&mut layout, &mut hidden, |_| true).expect("show");
    assert_eq!(layout.location(&PaneId::Workflow).expect("docked"), before);
}

#[test]
fn older_layout_without_the_workflow_pane_loads() {
    let (mut layout, mut hidden) =
        codemason_gui::dock::load_dock(&layout_without_workflow("before_workflow"));
    assert!(!layout.contains(&PaneId::Workflow));
    assert!(
        hidden.contains_key(&PaneId::Queue),
        "the file was read, not replaced by the default"
    );
    sync_visibility(&mut layout, &mut hidden, |pane| pane != PaneId::Queue).expect("open");
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        group_of(root, PaneId::Diff),
        Some(vec![PaneId::Diff, PaneId::Workflow])
    );
}

/// The split that holds `first` and `second` as its two children.
fn split_of(node: &Node<PaneId>, first: PaneId, second: PaneId) -> Option<SplitAxis> {
    let Node::Split {
        axis,
        first: left,
        second: right,
        ..
    } = node
    else {
        return None;
    };
    let is =
        |node: &Node<PaneId>, pane| matches!(node, Node::Tabs { panels, .. } if panels == &[pane]);
    if is(left, first) && is(right, second) {
        return Some(*axis);
    }
    split_of(left, first, second).or_else(|| split_of(right, first, second))
}

#[test]
fn editor_opens_right_of_the_chat_with_the_chat_visible() {
    let mut layout = default_layout();
    let mut hidden = HiddenPanes::new();
    // As at startup: no workflow is edited.
    sync_visibility(&mut layout, &mut hidden, |pane| {
        pane != PaneId::WorkflowEditor
    })
    .expect("hide");
    assert!(!layout.contains(&PaneId::WorkflowEditor));

    sync_visibility(&mut layout, &mut hidden, |_| true).expect("open");
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        split_of(root, PaneId::Messages, PaneId::WorkflowEditor),
        Some(SplitAxis::Horizontal)
    );
    for pane in [PaneId::Messages, PaneId::WorkflowEditor, PaneId::Prompt] {
        assert_eq!(layout.panel_state(&pane), PanelState::Front, "{pane:?}");
    }
    let permissions = PaneId::WorkflowEditor.permissions();
    assert!(permissions.closable && permissions.movable && permissions.floatable);
    assert_eq!(PaneId::WorkflowEditor.label(), "Editor");
}

#[test]
fn editor_can_be_moved_out_and_back() {
    let mut layout = default_layout();
    let before = layout.clone();
    let editor = PaneId::WorkflowEditor;
    let home = layout.location(&editor).expect("docked");
    layout
        .apply(craft_ui::docking::Action::Float {
            panel: editor,
            rect: [50.0, 50.0, 600.0, 400.0],
        })
        .expect("move out");
    assert_eq!(layout.validate(), Ok(()));
    assert!(layout.contains(&editor));
    let root = layout.root.as_ref().expect("root");
    assert_eq!(group_of(root, editor), None, "it floats");
    layout
        .apply(craft_ui::docking::Action::Move {
            panel: editor,
            anchor: PaneId::Messages,
            placement: craft_ui::docking::Placement::Split(craft_ui::docking::Zone::Right),
        })
        .expect("move back");
    assert_eq!(
        layout.location(&editor).expect("docked").anchor,
        home.anchor
    );
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        split_of(root, PaneId::Messages, editor),
        split_of(
            before.root.as_ref().expect("root"),
            PaneId::Messages,
            editor
        )
    );
}

#[test]
fn older_layout_without_the_editor_loads() {
    // As the version before saved it: the transcript alone above the prompt.
    let mut saved = default_layout();
    sync_visibility(&mut saved, &mut HiddenPanes::new(), |pane| {
        pane != PaneId::Queue
    })
    .expect("hide the queue");
    let mut value = serde_json::to_value(saved).expect("encode layout");
    assert!(remove_editor(&mut value["root"]), "{value}");
    let path = scratch_dir("before_editor").join("gui-layout.json");
    assert!(!value.to_string().contains("WorkflowEditor"));
    let queue = r#"{"Queue":{"floating":null,"anchor":"Diff",
        "placement":{"Tab":{"before":"Diff"}},"size":null,"stack":null}}"#;
    std::fs::write(&path, format!(r#"{{"layout":{value},"hidden":{queue}}}"#)).expect("write");
    let (mut layout, mut hidden) = codemason_gui::dock::load_dock(&path);
    assert!(!layout.contains(&PaneId::WorkflowEditor));
    assert!(
        hidden.contains_key(&PaneId::Queue),
        "the file was read, not replaced by the default"
    );
    sync_visibility(&mut layout, &mut hidden, |_| true).expect("open");
    let root = layout.root.as_ref().expect("root");
    assert_eq!(
        split_of(root, PaneId::Messages, PaneId::WorkflowEditor),
        Some(SplitAxis::Horizontal)
    );
    assert_eq!(layout.panel_state(&PaneId::Messages), PanelState::Front);
}

/// Replaces the split of the transcript and the editor with the transcript.
fn remove_editor(node: &mut serde_json::Value) -> bool {
    let Some(split) = node.get_mut("Split") else {
        return false;
    };
    let second = &split["second"]["Tabs"]["panels"];
    if second == &serde_json::json!(["WorkflowEditor"]) {
        *node = split["first"].take();
        return true;
    }
    remove_editor(&mut split["first"]) || remove_editor(&mut split["second"])
}

#[test]
fn closing_with_unsaved_changes_keeps_the_pane() {
    use codemason_app_core::app::workflow_editor::{Answer, Question};
    use codemason_app_core::workflow_editor::{Document, StepKind};
    use codemason_gui::dock::{close_in_app, pane_wanted};

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut app = support::make_app();
    let file = codemason_agent::workflow::WorkflowFile {
        name: "flow".to_string(),
        path: PathBuf::from("/project/.codemason/workflows/flow.json"),
        scope: codemason_agent::workflow::Scope::Project,
    };
    app.workflow_editor.document = Some(Document::create(file, Vec::new()));
    let editor = PaneId::WorkflowEditor;
    assert!(!pane_wanted(&app, editor));
    app.workflow_editor.shown = true;
    assert!(pane_wanted(&app, editor));
    assert!(app.change_workflow(|document| document.add_step(StepKind::Command)));

    assert_eq!(close_in_app(&mut app, editor), None);
    assert!(pane_wanted(&app, editor), "it asks first");
    assert!(matches!(
        app.workflow_editor.question,
        Some(Question::Unsaved(_))
    ));
    app.answer_workflow_question(Answer::Discard);
    assert!(!pane_wanted(&app, editor));
}
