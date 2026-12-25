//! `plan.json`: what a comparison or tracker run works on.

use std::path::Path;

use codemason_research::recipe::model::RecipeError;
use codemason_research::recipe::setup::{
    Alternative, Better, PLAN_FILE, Property, RecipePlan, load_plan, save_plan,
};
use codemason_research::{ResearchKind, ResearchName};

fn name() -> ResearchName {
    ResearchName::try_new("small-suvs").unwrap()
}

fn plan() -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: "how many sites recommend it".into(),
        alternatives: vec![Alternative {
            name: "Ford Puma".into(),
            sites: 2,
            yours: false,
            named_by: vec!["autocar.co.uk".into(), "which.co.uk".into()],
        }],
        also_seen: vec![Alternative {
            name: "MG ZS".into(),
            sites: 1,
            yours: true,
            named_by: Vec::new(),
        }],
        item_kind: "car".into(),
        properties: vec![Property {
            name: "Boot space".into(),
            look_for: "litres, seats up".into(),
            better: Better::Higher,
            weight: 3,
        }],
    }
}

/// Write `json` as the item's plan file.
fn write_raw(root: &Path, json: &str) {
    let dir = root.join("small-suvs");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(PLAN_FILE), json).unwrap();
}

/// The saved plan as JSON, changed by `edit`.
fn plan_json(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut json = serde_json::to_value(plan()).unwrap();
    edit(&mut json);
    json.to_string()
}

#[tokio::test]
async fn test_plan_round_trips() {
    let tmp = crate::test_temp_dir().unwrap();
    assert_eq!(load_plan(tmp.path(), &name()).await.unwrap(), None);
    save_plan(tmp.path(), &name(), &plan()).await.unwrap();
    assert_eq!(load_plan(tmp.path(), &name()).await.unwrap(), Some(plan()));
    let text = std::fs::read_to_string(tmp.path().join("small-suvs").join(PLAN_FILE)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["kind"], "compare");
    assert_eq!(json["properties"][0]["better"], "higher");
}

#[tokio::test]
async fn test_unreadable_plan_is_an_error_not_none() {
    let tmp = crate::test_temp_dir().unwrap();
    for bad in ["{\"kind\": \"compare\"", "[]", "{\"version\": 1}", ""] {
        write_raw(tmp.path(), bad);
        let err = load_plan(tmp.path(), &name()).await.unwrap_err();
        assert!(matches!(err, RecipeError::Plan { .. }), "{bad}: {err:?}");
        assert!(err.to_string().contains("small-suvs/plan.json"), "{err}");
    }
}

#[tokio::test]
async fn test_a_plan_from_a_newer_version_is_an_error_that_names_the_file() {
    let tmp = crate::test_temp_dir().unwrap();
    // A later version may have changed any field, so the version is what is
    // reported, not the field that no longer fits.
    write_raw(tmp.path(), r#"{"version": 2, "kind": {"new": "shape"}}"#);
    let text = load_plan(tmp.path(), &name())
        .await
        .unwrap_err()
        .to_string();
    assert!(text.contains("small-suvs/plan.json"), "{text}");
    assert!(text.contains("version 2"), "{text}");
}

#[tokio::test]
async fn test_weights_clamp_to_1_to_5() {
    let tmp = crate::test_temp_dir().unwrap();
    for (written, read) in [(0, 1), (-4, 1), (1, 1), (5, 5), (6, 5), (900, 5)] {
        write_raw(
            tmp.path(),
            &plan_json(|json| json["properties"][0]["weight"] = written.into()),
        );
        let plan = load_plan(tmp.path(), &name()).await.unwrap().unwrap();
        assert_eq!(plan.properties[0].weight, read, "{written}");
    }
}

#[tokio::test]
async fn test_a_plan_without_named_by_still_loads() {
    let tmp = crate::test_temp_dir().unwrap();
    write_raw(
        tmp.path(),
        &plan_json(|json| {
            json["alternatives"][0]
                .as_object_mut()
                .unwrap()
                .remove("named_by");
        }),
    );
    let plan = load_plan(tmp.path(), &name()).await.unwrap().unwrap();
    assert_eq!(plan.alternatives[0].named_by, Vec::<String>::new());
}

/// What a run scores with is what the next run loads.
#[tokio::test]
async fn test_save_plan_writes_the_valid_form() {
    let mut edited = plan();
    edited.properties[0].weight = 9;
    edited.properties[0].name = "Boot | space".into();
    edited.alternatives[0].name = " Ford\nPuma ".into();
    edited.also_seen[0].name = " \n".into();
    let valid = edited.clone().normalised();
    assert_eq!(valid.properties[0].weight, 5);
    assert_eq!(valid.properties[0].name, r"Boot \| space");
    assert_eq!(valid.alternatives[0].name, "Ford Puma");
    assert_eq!(valid.also_seen, [], "a blank name is no option");
    assert_eq!(valid.clone().normalised(), valid);

    let tmp = crate::test_temp_dir().unwrap();
    save_plan(tmp.path(), &name(), &edited).await.unwrap();
    let path = tmp.path().join("small-suvs").join(PLAN_FILE);
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(json["properties"][0]["weight"], 5);
    assert_eq!(load_plan(tmp.path(), &name()).await.unwrap(), Some(valid));
}
