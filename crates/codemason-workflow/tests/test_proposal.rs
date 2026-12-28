//! Tests for `Proposal`: a list of changes that fits or is refused as a whole.

use codemason_workflow::{
    CARD, Change, Edit, EditError, Effect, Exit, Input, Limits, Link, Mark, Misfit, Proposal, Role,
    Step, Workflow, apply, preview,
};

/// Laid out by hand: unusual spacing and key order.
const BASE: &str = r#"{
  "version": 1,
  "name": "demo",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" }
  },
  "steps": {
    "test": { "run": "cargo nextest run", "type": "command" },
    "build": {
      "type": "agent",
      "role": "builder",
      "prompt": "Build {{inputs.goal}}"
    },

    "review": {
      "type": "check",
      "role": "builder", "prompt": "Check {{steps.build.output}} for {{inputs.goal}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "ask": { "type": "approval", "message": "Keep {{steps.build.output}}?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "to": "review", "from": "test", "on": "done" },
    { "from": "review", "on": "confirmed", "to": "ask" }
  ],
  "layout": { "build": [0, 0], "test": [240,0], "review": [480, 0] }
}
"#;

fn command(run: &str) -> Step {
    Step::Command {
        run: run.into(),
        timeout_secs: None,
    }
}

fn link(from: &str, on: Exit, to: &str) -> Link {
    Link {
        from: from.into(),
        on,
        to: to.into(),
    }
}

fn parse(text: &str) -> Workflow {
    Workflow::parse(text).unwrap()
}

/// `text` with each pair replaced; the first of a pair must occur exactly once.
fn with(text: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(text.to_string(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from} in\n{text}");
        text.replacen(from, to, 1)
    })
}

fn proposal(changes: Vec<Change>) -> Proposal {
    Proposal::new(BASE, changes).unwrap().0
}

fn differs(proposal: &Proposal, text: &str) -> usize {
    match proposal.apply(text, |_| None) {
        Err(Misfit::Differs { item }) => item,
        other => panic!("{other:?}"),
    }
}

fn delete(id: &str) -> Change {
    Change::DeleteStep { id: id.into() }
}

#[test]
fn each_operation_reads_from_json() {
    let step = r#"{"type":"command","run":"ls"}"#;
    let link_members = r#""from":"a","on":"done","to":"b""#;
    let cases = [
        (
            format!(r#"{{"op":"add_step","id":"a","step":{step}}}"#),
            Change::AddStep {
                id: "a".into(),
                step: command("ls"),
            },
        ),
        (r#"{"op":"delete_step","id":"a"}"#.into(), delete("a")),
        (
            r#"{"op":"rename_step","from":"a","to":"b"}"#.into(),
            Change::RenameStep {
                from: "a".into(),
                to: "b".into(),
            },
        ),
        (
            format!(r#"{{"op":"set_step","id":"a","step":{step}}}"#),
            Change::SetStep {
                id: "a".into(),
                step: command("ls"),
            },
        ),
        (
            format!(r#"{{"op":"add_link",{link_members}}}"#),
            Change::AddLink {
                from: "a".into(),
                on: Exit::Done,
                to: "b".into(),
            },
        ),
        (
            format!(r#"{{"op":"delete_link",{link_members}}}"#),
            Change::DeleteLink {
                from: "a".into(),
                on: Exit::Done,
                to: "b".into(),
            },
        ),
        (
            r#"{"op":"set_description","text":"d"}"#.into(),
            Change::SetDescription { text: "d".into() },
        ),
        (
            r#"{"op":"set_limits","limits":{"parallel":2}}"#.into(),
            Change::SetLimits {
                limits: Limits {
                    parallel: 2,
                    ..Limits::default()
                },
            },
        ),
        (
            r#"{"op":"set_input","name":"i","input":{"required":true}}"#.into(),
            Change::SetInput {
                name: "i".into(),
                input: Input {
                    required: true,
                    default: None,
                },
            },
        ),
        (
            r#"{"op":"delete_input","name":"i"}"#.into(),
            Change::DeleteInput { name: "i".into() },
        ),
        (
            r#"{"op":"rename_input","from":"i","to":"j"}"#.into(),
            Change::RenameInput {
                from: "i".into(),
                to: "j".into(),
            },
        ),
        (
            r#"{"op":"set_role","name":"r","role":{"agent":"general"}}"#.into(),
            Change::SetRole {
                name: "r".into(),
                role: Role {
                    agent: "general".into(),
                    model: None,
                },
            },
        ),
        (
            r#"{"op":"delete_role","name":"r"}"#.into(),
            Change::DeleteRole { name: "r".into() },
        ),
        (
            r#"{"op":"rename_role","from":"r","to":"s"}"#.into(),
            Change::RenameRole {
                from: "r".into(),
                to: "s".into(),
            },
        ),
    ];
    for (json, change) in cases {
        let read: Change = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{json}: {e}"));
        assert_eq!(read, change, "{json}");
        let written = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&written).unwrap(), change);
    }

    for (json, said) in [
        (
            r#"{"op":"set_name","name":"x"}"#,
            "unknown variant `set_name`",
        ),
        (r#"{"op":"move_steps"}"#, "unknown variant `move_steps`"),
        (r#"{"op":"arrange"}"#, "unknown variant `arrange`"),
        (r#"{"id":"a"}"#, "missing field `op`"),
        (r#"{"op":"delete_step"}"#, "missing field `id`"),
        (
            r#"{"op":"delete_step","id":"a","at":[0,0]}"#,
            "unknown field `at`",
        ),
        (
            r#"{"op":"add_step","id":"a","step":{"type":"command","run":"ls","x":1}}"#,
            "unknown field `x`",
        ),
    ] {
        let error = serde_json::from_str::<Change>(json)
            .unwrap_err()
            .to_string();
        assert!(error.contains(said), "{json}: {error}");
    }
}

#[test]
fn gives_the_same_text_as_the_edits_by_hand() {
    let changes = vec![
        Change::AddStep {
            id: "lint".into(),
            step: command("cargo clippy"),
        },
        Change::AddLink {
            from: "build".into(),
            on: Exit::Failed,
            to: "lint".into(),
        },
        Change::RenameStep {
            from: "test".into(),
            to: "tests".into(),
        },
        Change::SetDescription {
            text: "Build it".into(),
        },
    ];
    let edits = |at| {
        [
            Edit::AddStep {
                id: "lint".into(),
                step: command("cargo clippy"),
                role: None,
                at,
            },
            Edit::AddLink(link("build", Exit::Failed, "lint")),
            Edit::RenameStep {
                from: "test".into(),
                to: "tests".into(),
            },
            Edit::SetDescription("Build it".into()),
        ]
    };
    for text in [BASE.to_owned(), BASE.replace('\n', "\r\n")] {
        let by_hand = |at| {
            edits(at)
                .iter()
                .fold(text.clone(), |text, edit| apply(&text, edit).unwrap().text)
        };
        let (proposal, new) = Proposal::new(&text, changes.clone()).unwrap();
        assert_eq!(new.text, by_hand(None));
        assert_eq!(new.workflow, parse(&new.text));
        assert_eq!(proposal.items().len(), 4);
        assert_eq!(proposal.items()[0].change, changes[0]);

        let placed = proposal
            .apply(&text, |before| {
                assert!(!before.steps.contains_key("lint"));
                Some([720.0, 0.0])
            })
            .unwrap();
        assert_eq!(placed.text, by_hand(Some([720.0, 0.0])));
        assert_eq!(placed.workflow.layout["lint"], [720.0, 0.0]);
    }
}

#[test]
fn one_bad_item_refuses_all() {
    let changes = vec![
        Change::SetDescription { text: "d".into() },
        delete("ask"),
        delete("nothing"),
        delete("test"),
    ];
    match Proposal::new(BASE, changes) {
        Err(Misfit::Refused {
            item: 2,
            source: EditError::Unknown(name),
        }) => assert_eq!(name, "nothing"),
        other => panic!("{other:?}"),
    }

    // All or nothing also when the text has changed since.
    let proposal = proposal(vec![
        Change::SetDescription { text: "d".into() },
        delete("ask"),
    ]);
    let text = apply(BASE, &Edit::DeleteStep { id: "ask".into() })
        .unwrap()
        .text;
    match proposal.apply(&text, |_| None) {
        Err(misfit @ Misfit::Refused { item: 1, .. }) => assert_eq!(
            misfit.to_string(),
            "change 2 cannot be made: `ask` does not exist"
        ),
        other => panic!("{other:?}"),
    }

    match Proposal::new("not json", vec![delete("ask")]) {
        Err(Misfit::Refused {
            item: 0,
            source: EditError::Parse(_),
        }) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_item_without_effect_is_refused() {
    let same_name = Change::RenameStep {
        from: "ask".into(),
        to: "ask".into(),
    };
    let same_step = Change::SetStep {
        id: "test".into(),
        step: command("cargo nextest run"),
    };
    let cases = [(vec![same_name], 0), (vec![delete("ask"), same_step], 1)];
    for (changes, expected) in cases {
        match Proposal::new(BASE, changes) {
            Err(Misfit::NoEffect { item }) => assert_eq!(item, expected),
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(Proposal::new(BASE, vec![]), Err(Misfit::Empty)));
}

#[test]
fn deleting_a_step_shows_its_links() {
    let proposal = proposal(vec![delete("test")]);
    assert_eq!(
        proposal.items()[0].effects,
        [
            Effect::Step {
                id: "test".into(),
                before: Some(command("cargo nextest run")),
                after: None,
            },
            Effect::Link {
                link: link("build", Exit::Done, "test"),
                is_added: false,
            },
            Effect::Link {
                link: link("test", Exit::Done, "review"),
                is_added: false,
            },
        ]
    );
}

/// Ids of the steps that are in an item's effects both before and after, each
/// with another content.
fn rewritten(change: Change) -> Vec<String> {
    proposal(vec![change]).items()[0]
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Step {
                id,
                before: Some(before),
                after: Some(after),
            } => {
                assert_ne!(before, after);
                assert_eq!(&parse(BASE).steps[id], before);
                Some(id.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn renaming_shows_rewritten_prompts() {
    let step = Change::RenameStep {
        from: "build".into(),
        to: "make".into(),
    };
    assert_eq!(rewritten(step), ["ask", "review"]);
    let input = Change::RenameInput {
        from: "goal".into(),
        to: "aim".into(),
    };
    assert_eq!(rewritten(input), ["build", "review"]);
    let role = Change::RenameRole {
        from: "builder".into(),
        to: "maker".into(),
    };
    assert_eq!(rewritten(role), ["build", "review"]);

    let items = proposal(vec![Change::RenameInput {
        from: "goal".into(),
        to: "aim".into(),
    }]);
    let input = Some(Input {
        required: true,
        default: None,
    });
    let effects = &items.items()[0].effects;
    assert!(effects.contains(&Effect::Input {
        name: "goal".into(),
        before: input.clone(),
        after: None,
    }));
    assert!(effects.contains(&Effect::Input {
        name: "aim".into(),
        before: None,
        after: input,
    }));
}

#[test]
fn an_edit_elsewhere_still_fits() {
    let proposal = proposal(vec![delete("ask")]);
    let text = with(
        BASE,
        &[
            ("cargo nextest run", "cargo test"),
            (r#""review": [480, 0]"#, r#""review": [500, 90]"#),
        ],
    );
    let result = proposal.apply(&text, |_| None).unwrap();
    assert!(!result.workflow.steps.contains_key("ask"));
    assert_eq!(result.workflow.steps["test"], command("cargo test"));
    assert_eq!(result.workflow.layout["review"], [500.0, 90.0]);
}

#[test]
fn an_edit_of_the_same_step_does_not_fit() {
    let set = proposal(vec![Change::SetStep {
        id: "test".into(),
        step: command("cargo build"),
    }]);
    let text = with(BASE, &[("cargo nextest run", "cargo test")]);
    assert_eq!(differs(&set, &text), 0);

    let delete = proposal(vec![
        Change::SetDescription { text: "d".into() },
        delete("test"),
    ]);
    assert_eq!(differs(&delete, &text), 1);

    let rename = proposal(vec![Change::RenameStep {
        from: "build".into(),
        to: "make".into(),
    }]);
    let text = with(BASE, &[("Keep {{", "Really keep {{")]);
    assert_eq!(differs(&rename, &text), 0);
}

#[test]
fn a_new_link_to_a_deleted_step_does_not_fit() {
    let proposal = proposal(vec![delete("test")]);
    let text = apply(BASE, &Edit::AddLink(link("test", Exit::Failed, "ask")))
        .unwrap()
        .text;
    assert_eq!(differs(&proposal, &text), 0);
}

#[test]
fn links_written_in_another_order_still_fit() {
    let proposal = proposal(vec![delete("test")]);
    let first = r#"{ "from": "build", "on": "done", "to": "test" }"#;
    let second = r#"{ "to": "review", "from": "test", "on": "done" }"#;
    let text = with(BASE, &[(first, "@"), (second, first), ("@", second)]);
    proposal.apply(&text, |_| None).unwrap();
}

#[test]
fn preview_keeps_what_is_removed() {
    let before = parse(BASE);
    let (_, after) = Proposal::new(
        BASE,
        vec![
            delete("test"),
            Change::AddStep {
                id: "lint".into(),
                step: command("cargo clippy"),
            },
            Change::AddLink {
                from: "build".into(),
                on: Exit::Done,
                to: "lint".into(),
            },
            Change::SetStep {
                id: "ask".into(),
                step: Step::Approval {
                    message: "Keep?".into(),
                },
            },
        ],
    )
    .unwrap();
    let shown = preview(&before, &after.workflow);

    let marks: Vec<_> = shown
        .steps
        .iter()
        .map(|(id, m)| (id.as_str(), *m))
        .collect();
    assert_eq!(
        marks,
        [
            ("ask", Mark::Changed),
            ("lint", Mark::New),
            ("test", Mark::Removed)
        ]
    );
    assert_eq!(
        shown.links,
        [
            (link("build", Exit::Done, "test"), Mark::Removed),
            (link("test", Exit::Done, "review"), Mark::Removed),
            (link("build", Exit::Done, "lint"), Mark::New),
        ]
    );
    assert_eq!(shown.workflow.steps["test"], before.steps["test"]);
    assert_eq!(shown.workflow.steps["ask"], after.workflow.steps["ask"]);
    assert_eq!(shown.workflow.layout["test"], [240.0, 0.0]);
    assert_eq!(shown.workflow.links.len(), 4);
}

#[test]
fn preview_of_a_rename_has_both_ids_and_one_stored_position() {
    let before = parse(BASE);
    let (_, after) = Proposal::new(
        BASE,
        vec![
            Change::RenameStep {
                from: "test".into(),
                to: "tests".into(),
            },
            Change::RenameRole {
                from: "builder".into(),
                to: "maker".into(),
            },
            delete("build"),
        ],
    )
    .unwrap();
    let shown = preview(&before, &after.workflow);
    assert_eq!(shown.steps["test"], Mark::Removed);
    assert_eq!(shown.steps["tests"], Mark::New);
    // The new id has the position, so the removed card is arranged beside it.
    assert_eq!(shown.workflow.layout["tests"], [240.0, 0.0]);
    assert!(!shown.workflow.layout.contains_key("test"));
    // A removed step can still name its role.
    assert_eq!(shown.workflow.roles["builder"], before.roles["builder"]);
}

/// A step that differs is never where another card would cover it.
#[test]
fn preview_keeps_marked_steps_clear() {
    let kept = |removed: [f64; 2], others: &[(&str, [f64; 2])]| {
        let mut before = parse(BASE);
        before.layout.insert("test".into(), removed);
        let mut after = before.clone();
        after.steps.remove("test");
        after.links.retain(|l| l.from != "test" && l.to != "test");
        after.layout.remove("test");
        for (id, at) in others {
            after.steps.insert((*id).into(), command("true"));
            after.layout.insert((*id).into(), *at);
        }
        let shown = preview(&before, &after).workflow;
        let placed = codemason_workflow::layout(&shown);
        let places: Vec<_> = placed.values().collect();
        for (at, a) in places.iter().enumerate() {
            for b in &places[at + 1..] {
                let is_apart = (a[0] - b[0]).abs() >= CARD[0] || (a[1] - b[1]).abs() >= CARD[1];
                assert!(is_apart, "{a:?} {b:?}");
            }
        }
        shown.layout
    };
    // Near a new step, from each side.
    for near in [[20.0, 130.0], [-170.0, 60.0], [100.0, 185.0]] {
        let layout = kept(near, &[("lint", [0.0, 120.0])]);
        assert_eq!(layout["lint"], [0.0, 120.0]);
        assert!(!layout.contains_key("test"), "{near:?}");
    }
    // Beside it, it stays.
    let layout = kept([176.0, 120.0], &[("lint", [0.0, 120.0])]);
    assert_eq!(layout["test"], [176.0, 120.0]);
    // A changed step that the person has put below another one.
    let layout = kept([0.0, 300.0], &[("ask", [470.0, 10.0])]);
    assert!(layout.contains_key("review") && !layout.contains_key("ask"));
}

/// Each change, what it is shown to do, and an edit of the same thing by the
/// person, after which it no longer fits.
#[test]
fn every_kind_of_change_must_still_fit() {
    let goal = Input {
        required: true,
        default: None,
    };
    let new_goal = Input {
        required: false,
        default: Some("x".into()),
    };
    let builder = Role {
        agent: "general".into(),
        model: None,
    };
    let explorer = Role {
        agent: "explore".into(),
        model: None,
    };
    let limits = Limits {
        parallel: 2,
        ..Limits::default()
    };
    let other_goal = (
        r#""required": true }"#,
        r#""required": true, "default": "y" }"#,
    );
    let other_role = (r#""general" }"#, r#""general", "model": "a/b" }"#);
    let version = r#""version": 1,"#;
    let cases = [
        (
            Change::SetInput {
                name: "goal".into(),
                input: new_goal.clone(),
            },
            Effect::Input {
                name: "goal".into(),
                before: Some(goal.clone()),
                after: Some(new_goal),
            },
            other_goal,
        ),
        (
            Change::DeleteInput {
                name: "goal".into(),
            },
            Effect::Input {
                name: "goal".into(),
                before: Some(goal),
                after: None,
            },
            other_goal,
        ),
        (
            Change::SetRole {
                name: "builder".into(),
                role: explorer.clone(),
            },
            Effect::Role {
                name: "builder".into(),
                before: Some(builder.clone()),
                after: Some(explorer),
            },
            other_role,
        ),
        (
            Change::DeleteRole {
                name: "builder".into(),
            },
            Effect::Role {
                name: "builder".into(),
                before: Some(builder),
                after: None,
            },
            other_role,
        ),
        (
            Change::SetLimits { limits },
            Effect::Limits {
                before: Limits::default(),
                after: limits,
            },
            (version, r#""version": 1, "limits": { "minutes": 10 },"#),
        ),
        (
            Change::SetDescription {
                text: "theirs".into(),
            },
            Effect::Description {
                before: String::new(),
                after: "theirs".into(),
            },
            (version, r#""version": 1, "description": "mine","#),
        ),
        (
            Change::DeleteLink {
                from: "build".into(),
                on: Exit::Done,
                to: "test".into(),
            },
            Effect::Link {
                link: link("build", Exit::Done, "test"),
                is_added: false,
            },
            // The same link once more: after the deletion it would still be there.
            (
                r#""links": ["#,
                r#""links": [ { "from": "build", "on": "done", "to": "test" },"#,
            ),
        ),
    ];
    for (change, effect, edit) in cases {
        let proposal = proposal(vec![delete("ask"), change.clone()]);
        assert_eq!(proposal.items()[1].effects, [effect], "{change:?}");
        proposal.apply(BASE, |_| None).unwrap();
        assert_eq!(differs(&proposal, &with(BASE, &[edit])), 1, "{change:?}");
    }
}

#[test]
fn a_link_that_is_there_twice_cannot_be_deleted() {
    let text = link_written_twice(BASE);
    let change = Change::DeleteLink {
        from: "build".into(),
        on: Exit::Done,
        to: "test".into(),
    };
    match Proposal::new(&text, vec![delete("ask"), change]) {
        Err(misfit @ Misfit::Repeated { item: 1 }) => assert_eq!(
            misfit.to_string(),
            "change 2 would leave the link: the workflow has it more than once"
        ),
        other => panic!("{other:?}"),
    }
}

/// `text` with the link from `build` to `test` written a second time.
fn link_written_twice(text: &str) -> String {
    let text = with(
        text,
        &[(
            r#""links": ["#,
            r#""links": [ { "from": "build", "on": "done", "to": "test" },"#,
        )],
    );
    let twice = link("build", Exit::Done, "test");
    assert_eq!(
        parse(&text).links.iter().filter(|l| **l == twice).count(),
        2
    );
    text
}
