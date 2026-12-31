//! The `DESK` switch: off unless a person turned it on.

use codemason_config::desk::{self, Started};
use codemason_config::{Config, DeskConfig};
use serde_json::{Value, json};
use serial_test::serial;

/// Gives the config its usual place back, and the switch its usual state.
struct Restore(#[allow(dead_code)] tempfile::TempDir);

impl Drop for Restore {
    fn drop(&mut self) {
        Config::set_config_write_target(None);
        desk::start(&DeskConfig::default(), false);
    }
}

/// Has the config written to a file of the test, which starts as `content`.
fn config_file(content: &Value) -> (Restore, std::path::PathBuf) {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.json");
    std::fs::write(&path, content.to_string()).unwrap();
    Config::set_config_write_target(Some(path.clone()));
    (Restore(dir), path)
}

fn read(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// A config with this switch.
fn config_with(desk: DeskConfig) -> Config {
    let mut config = Config::default();
    config.desk = desk;
    config
}

fn saved(on: bool, proof: &str) -> DeskConfig {
    DeskConfig {
        on,
        proof: proof.to_string(),
    }
}

#[test]
#[serial]
fn it_is_off_by_default() {
    assert_eq!(Config::default().desk, saved(false, ""));
    assert_eq!(desk::start(&DeskConfig::default(), false), Started::Off);
    assert!(!desk::is_on());
    let text = serde_json::to_string(&Config::default()).unwrap();
    assert!(!text.contains("\"desk\""));
}

#[test]
#[serial]
fn a_saved_on_without_a_proof_is_off_and_reported() {
    assert_eq!(desk::start(&saved(true, "x"), false), Started::Unproven);
    assert!(!desk::is_on());
    // A proof alone does not turn it on.
    assert_eq!(desk::start(&saved(false, "x"), true), Started::Off);
    assert!(!desk::is_on());
    assert_eq!(desk::start(&saved(true, "x"), true), Started::On);
    assert!(desk::is_on());
}

#[test]
#[serial]
fn turning_it_on_and_off_keeps_the_other_keys() {
    let others = json!({"yolo": false, "of_a_later_version": [1, 2]});
    let (_dir, path) = config_file(&others);
    desk::turn_on("abc").unwrap();
    assert!(desk::is_on());
    let mut expected = others.clone();
    expected["desk"] = json!({"on": true, "proof": "abc"});
    assert_eq!(read(&path), expected);
    let loaded: Config = serde_json::from_value(read(&path)).unwrap();
    assert_eq!(loaded.desk, saved(true, "abc"));

    desk::turn_off().unwrap();
    assert!(!desk::is_on());
    assert_eq!(read(&path), others);
}

#[test]
#[serial]
fn a_file_that_cannot_be_written_is_told_and_off_still_holds() {
    let (_dir, path) = config_file(&json!({}));
    std::fs::write(&path, "not json").unwrap();
    // The person asked for it: it holds until the app ends, but is not saved.
    assert!(desk::turn_on("abc").is_err());
    assert!(desk::is_on());
    assert!(desk::turn_off().is_err());
    assert!(!desk::is_on());
}

#[test]
#[serial]
fn reading_the_config_again_never_turns_it_on() {
    desk::start(&DeskConfig::default(), false);
    let config = config_with(saved(true, "abc"));
    codemason_config::sync_runtime_flags(&config);
    assert!(!desk::is_on());
}

#[test]
fn a_project_file_cannot_set_it() {
    let project = config_with(saved(true, "abc"));
    let merged = Config::merge_project(Config::default(), project.clone());
    assert_eq!(merged.desk, DeskConfig::default());

    let user = config_with(saved(true, "of the user"));
    assert_eq!(Config::merge_project(user.clone(), project).desk, user.desk);
    let kept = Config::merge_project(user.clone(), Config::default());
    assert_eq!(kept.desk, user.desk);
}
