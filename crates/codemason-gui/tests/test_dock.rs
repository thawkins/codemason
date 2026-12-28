//! Tests for the dockable pane layout model (`codemason_gui::dock`).
//!
//! Every file the tests write lives under `target/temp/` resolved from
//! `CARGO_MANIFEST_DIR`, so a run leaves the working tree untouched.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use craft_ui::docking::{Layout, PanelState};

use codemason_gui::dock::{
    HiddenPanes, PaneId, default_layout, fit_prompt, load_layout, pin_left_tabs, save_layout,
    sync_visibility, toggle_pane,
};
use craft_ui::docking::Node;
use craft_ui::layout::SplitSize;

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
        Some(vec![PaneId::Queue, PaneId::Diff])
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
        Some(vec![PaneId::Queue, PaneId::Diff]),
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
    let right = r#"{"Tabs":{"panels":["Queue","Diff"],"active":0}}"#;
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

/// The panes of the group that `pane` is a tab of, wherever that is.
fn tabs_beside(layout: &Layout<PaneId>, pane: PaneId) -> Option<Vec<PaneId>> {
    let docked = layout.root.iter();
    let mut roots = docked.chain(layout.floating.iter().map(|window| &window.root));
    roots.find_map(|root| group_of(root, pane))
}

const CHAT_TABS: [PaneId; 3] = [PaneId::Messages, PaneId::Workflow, PaneId::SessionMap];

/// Writes `layout` as an older version did, with `hidden` as JSON.
fn write_older(name: &str, layout: &serde_json::Value, hidden: &str) -> PathBuf {
    let path = scratch_dir(name).join("gui-layout.json");
    let file = format!(r#"{{"layout":{layout},"hidden":{hidden}}}"#);
    std::fs::write(&path, file).expect("write layout");
    path
}

/// A width of the left column that the default layout does not have, so that a
/// test sees whether a file was used or the default took its place.
const OWN_WIDTH: SplitSize = SplitSize::Ratio(0.4375);

/// `layout` with [`OWN_WIDTH`].
fn with_own_width(mut layout: Layout<PaneId>) -> Layout<PaneId> {
    let Some(Node::Split { size, .. }) = &mut layout.root else {
        panic!("not split: {layout:?}");
    };
    assert_ne!(*size, OWN_WIDTH);
    *size = OWN_WIDTH;
    layout
}

/// Whether `layout` came from [`with_own_width`].
fn has_own_width(layout: &Layout<PaneId>) -> bool {
    matches!(&layout.root, Some(Node::Split { size, .. }) if *size == OWN_WIDTH)
}

/// The default layout [`with_own_width`] as JSON, with the group of the
/// transcript and that of the right column replaced by these nodes.
fn older_layout(chat: &str, right: &str) -> serde_json::Value {
    let current = serde_json::to_string(&with_own_width(default_layout())).expect("encode layout");
    let tabs = |panels: &str| format!(r#"{{"Tabs":{{"panels":[{panels}],"active":0}}}}"#);
    let (now_chat, now_right) = (
        tabs(r#""Messages","Workflow","SessionMap""#),
        tabs(r#""Queue","Diff""#),
    );
    assert!(
        current.contains(&now_chat) && current.contains(&now_right),
        "{current}"
    );
    let old = current.replace(&now_chat, chat).replace(&now_right, right);
    serde_json::from_str(&old).expect("decode layout")
}

/// The place of a hidden pane as an older version saved it.
fn place(pane: &str, anchor: &str, before: &str) -> String {
    format!(
        r#""{pane}":{{"floating":null,"anchor":"{anchor}",
        "placement":{{"Tab":{{"before":{before}}}}},"size":null,"stack":null}}"#
    )
}

#[test]
fn the_workflow_is_a_tab_beside_the_transcript() {
    let layout = default_layout();
    assert_eq!(
        tabs_beside(&layout, PaneId::Messages),
        Some(CHAT_TABS.to_vec())
    );
    assert_eq!(layout.panel_state(&PaneId::Messages), PanelState::Front);
    assert_eq!(PaneId::Messages.label(), "Transcript");
    assert_eq!(
        serde_json::to_string(&PaneId::Messages).expect("encode"),
        r#""Messages""#,
        "the stored name stays"
    );
    let transcript = PaneId::Messages.permissions();
    assert!(transcript.accepts_tabs);
    assert!(!transcript.closable && !transcript.movable && !transcript.floatable);
    let workflow = PaneId::Workflow.permissions();
    assert!(!workflow.closable && workflow.movable && workflow.floatable);
    assert!(workflow.accepts_tabs);

    // Nothing closes or hides either.
    let mut app = support::make_app();
    for pane in CHAT_TABS {
        assert!(codemason_gui::dock::pane_wanted(&app, pane), "{pane:?}");
        assert_eq!(codemason_gui::dock::close_in_app(&mut app, pane), None);
        assert!(codemason_gui::dock::pane_wanted(&app, pane), "{pane:?}");
    }
}

#[test]
fn older_layouts_get_the_tab_beside_the_transcript_once() {
    let chat = r#"{"Tabs":{"panels":["Messages"],"active":0}}"#;
    let with_teams = r#"{"Split":{"axis":"Horizontal","size":{"Ratio":0.4},
        "first":{"Tabs":{"panels":["Messages"],"active":0}},
        "second":{"Tabs":{"panels":["Teams"],"active":0}}}}"#;
    let shown = r#"{"Tabs":{"panels":["Queue","Diff","Workflow"],"active":2}}"#;
    let not_shown = r#"{"Tabs":{"panels":["Queue","Diff"],"active":0}}"#;
    let hidden = format!("{{{}}}", place("Workflow", "Diff", "null"));
    let both_hidden = format!(
        "{{{},{}}}",
        place("Workflow", "Diff", "null"),
        place("Teams", "Messages", "null")
    );
    for (name, layout, hidden) in [
        ("shown", older_layout(chat, shown), "{}"),
        ("hidden", older_layout(chat, not_shown), &*hidden),
        ("unknown", older_layout(chat, not_shown), "{}"),
        ("teams_shown", older_layout(with_teams, shown), "{}"),
        ("teams_hidden", older_layout(chat, not_shown), &both_hidden),
    ] {
        let path = write_older(&format!("older_{name}"), &layout, hidden);
        let (loaded, places) = codemason_gui::dock::load_dock(&path);
        assert_eq!(loaded.validate(), Ok(()), "{name}");
        assert!(has_own_width(&loaded), "{name}: the file was used");
        assert_eq!(
            tabs_beside(&loaded, PaneId::Messages),
            Some(CHAT_TABS.to_vec()),
            "{name}"
        );
        assert_eq!(
            loaded.panel_state(&PaneId::Messages),
            PanelState::Front,
            "{name}: the transcript stays in front"
        );
        assert_eq!(
            tabs_beside(&loaded, PaneId::Diff),
            Some(vec![PaneId::Queue, PaneId::Diff]),
            "{name}: the file was read"
        );
        assert!(!places.contains_key(&PaneId::Workflow), "{name}");
    }

    // Written by this version, then by an older one, which has the workflow
    // elsewhere and does not know what else the file says.
    let path = write_older("older_again", &older_layout(chat, shown), "{}");
    let (loaded, places) = codemason_gui::dock::load_dock(&path);
    codemason_gui::dock::save_dock(&path, &loaded, &places).expect("save");
    let text = std::fs::read_to_string(&path).expect("read");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("decode");
    let file = value.as_object_mut().expect("a file");
    file.retain(|key, _| key == "layout" || key == "hidden");
    file.insert("layout".to_string(), older_layout(chat, shown));
    std::fs::write(&path, value.to_string()).expect("write");
    let (loaded, _) = codemason_gui::dock::load_dock(&path);
    assert_eq!(
        tabs_beside(&loaded, PaneId::Messages),
        Some(CHAT_TABS.to_vec())
    );
}

#[test]
fn a_hidden_pane_does_not_come_back_beside_the_moved_workflow() {
    let chat = r#"{"Tabs":{"panels":["Messages"],"active":0}}"#;
    let right = r#"{"Tabs":{"panels":["Diff","Workflow"],"active":0}}"#;
    let queue = format!("{{{}}}", place("Queue", "Workflow", r#""Workflow""#));
    let path = write_older("older_queue", &older_layout(chat, right), &queue);
    let (mut layout, mut hidden) = codemason_gui::dock::load_dock(&path);
    sync_visibility(&mut layout, &mut hidden, |_| true).expect("show the queue");
    let beside = tabs_beside(&layout, PaneId::Queue).expect("shown");
    assert!(!beside.contains(&PaneId::Messages), "{beside:?}");
}

#[test]
fn a_window_that_held_only_a_removed_pane_is_gone() {
    let mut layout = with_own_width(default_layout());
    layout
        .apply(craft_ui::docking::Action::Float {
            panel: PaneId::Workflow,
            rect: [50.0, 50.0, 600.0, 400.0],
        })
        .expect("move out");
    let text = serde_json::to_string(&layout).expect("encode");
    let text = text.replace(r#"["Workflow"]"#, r#"["Teams"]"#);
    let value = serde_json::from_str(&text).expect("decode");
    let path = write_older("teams_window", &value, "{}");
    let (loaded, _) = codemason_gui::dock::load_dock(&path);
    assert!(has_own_width(&loaded), "the file was used");
    assert_eq!(loaded.floating.len(), 0);
    assert_eq!(
        tabs_beside(&loaded, PaneId::Messages),
        Some(CHAT_TABS.to_vec())
    );
    assert_eq!(
        tabs_beside(&loaded, PaneId::Diff),
        Some(vec![PaneId::Queue, PaneId::Diff])
    );
}

#[test]
fn the_place_that_a_person_gave_the_workflow_is_kept() {
    its_place_is_kept(PaneId::Workflow);
}

#[test]
fn the_place_that_a_person_gave_the_map_is_kept() {
    its_place_is_kept(PaneId::SessionMap);
}

/// Checks that `panel` is after a restart where a person has put it.
#[track_caller]
fn its_place_is_kept(panel: PaneId) {
    use craft_ui::docking::{Action, Placement, Zone};
    let anchor = PaneId::Messages;
    let rect = [50.0, 50.0, 600.0, 400.0];
    let placement = Placement::Split(Zone::Right);
    for (name, action) in [
        ("front", Action::Activate { panel }),
        (
            "beside",
            Action::Move {
                panel,
                anchor,
                placement,
            },
        ),
        ("window", Action::Float { panel, rect }),
    ] {
        let path = scratch_dir(&format!("{panel:?}_{name}")).join("gui-layout.json");
        let mut layout = default_layout();
        layout.apply(action).expect("move");
        for _ in 0..2 {
            codemason_gui::dock::save_dock(&path, &layout, &HiddenPanes::new()).expect("save");
            let (loaded, _) = codemason_gui::dock::load_dock(&path);
            assert_eq!(loaded, layout, "{panel:?} {name}");
            assert_eq!(
                loaded.panel_state(&panel),
                PanelState::Front,
                "{panel:?} {name}: also what is in front"
            );
        }
    }
}

#[test]
fn the_session_map_is_a_tab_beside_the_workflow() {
    let pane = PaneId::SessionMap;
    let layout = default_layout();
    assert_eq!(tabs_beside(&layout, pane), Some(CHAT_TABS.to_vec()));
    assert_eq!(layout.panel_state(&pane), PanelState::Open, "not in front");
    assert_eq!(pane.label(), "Session map");
    assert_eq!(pane.permissions(), PaneId::Workflow.permissions());
    assert!(pane.can_tear_off());
    assert!(!pane.is_fixed_tab());
}

/// A file of the version before the session map, whose layout has these tabs in the
/// group of the transcript and in the right column.
fn before_the_map(name: &str, chat: &str, right: &str) -> PathBuf {
    let path = scratch_dir(&format!("before_the_map_{name}")).join("gui-layout.json");
    let layout = older_layout(chat, right);
    let file = format!(r#"{{"layout":{layout},"hidden":{{}},"workflow_tab":true}}"#);
    std::fs::write(&path, file).expect("write layout");
    path
}

#[test]
fn an_older_layout_gets_the_map_tab_once() {
    use codemason_gui::dock::{load_dock, save_dock};
    use craft_ui::docking::{Action, Placement, Zone};
    let tabs = |panels: &str, active: usize| {
        format!(r#"{{"Tabs":{{"panels":[{panels}],"active":{active}}}}}"#)
    };
    let right = tabs(r#""Queue","Diff""#, 0);
    let both = r#""Messages","Workflow""#;
    let map = PaneId::SessionMap;
    let (transcript, workflow) = (PaneId::Messages, PaneId::Workflow);
    for (name, chat, right, wanted, front) in [
        (
            "plain",
            tabs(both, 0),
            &right,
            CHAT_TABS.to_vec(),
            transcript,
        ),
        // What the person had in front stays there.
        (
            "workflow",
            tabs(both, 1),
            &right,
            CHAT_TABS.to_vec(),
            workflow,
        ),
        (
            "diff_last",
            tabs(r#""Messages","Workflow","Diff""#, 0),
            &tabs(r#""Queue""#, 0),
            vec![transcript, workflow, map, PaneId::Diff],
            transcript,
        ),
        // Where the workflow was moved away, the map is beside the transcript.
        (
            "moved",
            tabs(r#""Messages""#, 0),
            &tabs(r#""Queue","Diff","Workflow""#, 2),
            vec![transcript, map],
            transcript,
        ),
        // The same where it floats inside the dock.
        (
            "floating",
            tabs(r#""Messages""#, 0),
            &right,
            vec![transcript, map],
            transcript,
        ),
    ] {
        let path = before_the_map(name, &chat, right);
        if name == "floating" {
            let mut layout = default_layout();
            let rect = [50.0, 50.0, 600.0, 400.0];
            let panel = workflow;
            layout.apply(Action::Float { panel, rect }).expect("float");
            let window = serde_json::to_value(&layout).expect("encode")["floating"].take();
            let text = std::fs::read_to_string(&path).expect("read layout");
            let mut file: serde_json::Value = serde_json::from_str(&text).expect("parse");
            file["layout"]["floating"] = window;
            std::fs::write(&path, file.to_string()).expect("write layout");
        }
        let (mut layout, hidden) = load_dock(&path);
        assert!(has_own_width(&layout), "{name}: the file was used");
        assert_eq!(layout.validate(), Ok(()), "{name}");
        assert_eq!(tabs_beside(&layout, map), Some(wanted), "{name}");
        assert_eq!(layout.panel_state(&front), PanelState::Front, "{name}");
        // The workflow stays where it was, and in front there.
        if name == "moved" || name == "floating" {
            assert_eq!(layout.panel_state(&workflow), PanelState::Front);
        }
        assert_eq!(layout.floating.len(), usize::from(name == "floating"));

        // Only once: it is not put back there.
        layout
            .apply(Action::Move {
                panel: map,
                anchor: PaneId::Queue,
                placement: Placement::Split(Zone::Bottom),
            })
            .expect("move");
        save_dock(&path, &layout, &hidden).expect("save");
        assert_eq!(load_dock(&path).0, layout, "{name}");
    }
}

/// Both changes of an older file at once: the left column floats, and the map is new.
#[test]
fn an_older_layout_with_a_floating_sidebar_gets_the_map_too() {
    use craft_ui::docking::{Action, Target};
    let mut layout = default_layout();
    let to = Target::Float {
        rect: Some([300.0, 200.0, 500.0, 400.0]),
    };
    let panel = PaneId::Sessions;
    layout
        .apply(Action::MoveGroup { panel, to })
        .expect("float");
    let panel = PaneId::SessionMap;
    layout.apply(Action::Close { panel }).expect("no map yet");
    let path = scratch_dir("floating_before_the_map").join("gui-layout.json");
    let layout = serde_json::to_value(&layout).expect("encode");
    let file = serde_json::json!({ "layout": layout, "hidden": {}, "workflow_tab": true });
    std::fs::write(&path, file.to_string()).expect("write layout");
    assert_eq!(codemason_gui::dock::load_dock(&path).0, default_layout());
}

#[test]
fn a_hidden_pane_that_was_moved_reopens_where_it_was() {
    use craft_ui::docking::{Action, Placement, Zone};
    let (panel, anchor) = (PaneId::Diff, PaneId::Messages);
    let placement = Placement::Split(Zone::Bottom);
    let mut layout = default_layout();
    layout
        .apply(Action::Move {
            panel,
            anchor,
            placement,
        })
        .expect("move below the transcript");
    let before = layout.location(&panel).expect("docked");
    let mut hidden = HiddenPanes::new();
    sync_visibility(&mut layout, &mut hidden, |pane| pane != panel).expect("hide");

    // Also after a restart.
    let path = scratch_dir("diff_reopens").join("gui-layout.json");
    codemason_gui::dock::save_dock(&path, &layout, &hidden).expect("save");
    let (mut layout, mut hidden) = codemason_gui::dock::load_dock(&path);
    assert!(!layout.contains(&panel));
    sync_visibility(&mut layout, &mut hidden, |_| true).expect("show");
    assert_eq!(layout.location(&panel).expect("docked"), before);
}

#[test]
fn a_layout_without_the_transcript_starts_with_it_in_front() {
    let right = r#"{"Tabs":{"panels":["Diff"],"active":0}}"#;
    let queue = r#"{"Tabs":{"panels":["Queue"],"active":0}}"#;
    let workflow = r#"{"Tabs":{"panels":["Workflow"],"active":0}}"#;
    for (name, chat, marker) in [
        ("neither", queue, false),
        ("neither_new", queue, true),
        ("workflow", workflow, false),
        ("workflow_new", workflow, true),
    ] {
        let layout = older_layout(chat, right);
        let path = scratch_dir(&format!("no_transcript_{name}")).join("gui-layout.json");
        let file = format!(r#"{{"layout":{layout},"hidden":{{}},"workflow_tab":{marker}}}"#);
        std::fs::write(&path, file).expect("write layout");
        let (mut layout, mut hidden) = codemason_gui::dock::load_dock(&path);
        assert!(
            !layout.contains(&PaneId::Messages),
            "{name}: the file was read"
        );
        sync_visibility(&mut layout, &mut hidden, |_| true).expect("show");
        assert_eq!(
            layout.panel_state(&PaneId::Messages),
            PanelState::Front,
            "{name}: {layout:?}"
        );
    }
}
