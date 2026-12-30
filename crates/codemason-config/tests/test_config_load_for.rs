//! `Config::load_for` (spec MULTISESSION, milestone M6).
//!
//! A session working in another project must read that project's
//! `.codemason/codemason.json`, not the one in the process cwd. Fixtures live under
//! the git-ignored `target/temp/` tree. `XDG_CONFIG_HOME` is pointed at an
//! empty directory so the user's real global config cannot leak in; the env
//! mutation is serialised and restored.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

/// A fresh fixture directory unique to `name`.
fn fixture(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/config_load_for")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    dir.canonicalize().expect("canonical fixture")
}

/// Writes `<project>/.codemason/codemason.json`.
fn write_project_config(project: &Path, json: &str) {
    let dir = project.join(".codemason");
    std::fs::create_dir_all(&dir).expect(".codemason");
    std::fs::write(dir.join("codemason.json"), json).expect("codemason.json");
}

/// Runs `body` with `XDG_CONFIG_HOME` pointed at an empty directory and the
/// config env overrides cleared, restoring all three afterwards.
fn with_isolated_env(root: &Path, body: impl FnOnce()) {
    let keys = [
        "XDG_CONFIG_HOME",
        "CODEMASON_CONFIG",
        "CODEMASON_CONFIG_CONTENT",
    ];
    let saved: Vec<Option<String>> = keys.iter().map(|k| std::env::var(k).ok()).collect();
    let xdg = root.join("xdg");
    std::fs::create_dir_all(&xdg).expect("xdg dir");
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &xdg);
        std::env::remove_var("CODEMASON_CONFIG");
        std::env::remove_var("CODEMASON_CONFIG_CONTENT");
    }
    body();
    unsafe {
        for (key, value) in keys.iter().zip(saved) {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[test]
#[serial_test::serial]
fn test_config_load_for_reads_the_given_projects_config() {
    let root = fixture("reads_project");
    let project = root.join("other_project");
    write_project_config(&project, r#"{ "default_agent": "plan" }"#);

    with_isolated_env(&root, || {
        let config = codemason_config::Config::load_for(&project).expect("load_for");
        assert_eq!(config.default_agent, "plan");
        assert!(
            config
                .config_paths
                .contains(&project.join(".codemason").join("codemason.json")),
            "the project file is recorded with its full path: {:?}",
            config.config_paths
        );
    });
}

#[test]
#[serial_test::serial]
fn test_config_load_for_sees_an_edited_project_config() {
    let root = fixture("sees_edit");
    let project = root.join("other_project");
    write_project_config(&project, r#"{ "default_agent": "plan" }"#);

    with_isolated_env(&root, || {
        let first = codemason_config::Config::load_for(&project).expect("first load");
        assert_eq!(first.default_agent, "plan");

        // A different size invalidates the cached entry even within one
        // mtime tick.
        write_project_config(&project, r#"{ "default_agent": "general-purpose" }"#);
        let second = codemason_config::Config::load_for(&project).expect("second load");
        assert_eq!(second.default_agent, "general-purpose");
    });
}

#[test]
#[serial_test::serial]
fn test_config_load_for_keeps_projects_apart() {
    let root = fixture("apart");
    let one = root.join("one");
    let two = root.join("two");
    write_project_config(&one, r#"{ "default_agent": "plan" }"#);
    write_project_config(&two, r#"{ "default_agent": "explore" }"#);

    with_isolated_env(&root, || {
        // Interleaved loads must not serve one project's cached config for
        // the other.
        for _ in 0..2 {
            assert_eq!(
                codemason_config::Config::load_for(&one)
                    .expect("one")
                    .default_agent,
                "plan"
            );
            assert_eq!(
                codemason_config::Config::load_for(&two)
                    .expect("two")
                    .default_agent,
                "explore"
            );
        }
    });
}

#[test]
#[serial_test::serial]
fn load_own_is_the_user_and_the_folder_alone() {
    let root = fixture("own");
    let (launch, project, bare) = (root.join("launch"), root.join("project"), root.join("bare"));
    write_project_config(&launch, r#"{ "username": "launch" }"#);
    write_project_config(&project, r#"{ "username": "project" }"#);
    std::fs::create_dir_all(&bare).unwrap();
    let explicit = root.join("explicit.json");
    std::fs::write(&explicit, r#"{ "username": "explicit" }"#).unwrap();

    with_isolated_env(&root, || {
        let user = root.join("xdg/codemason/codemason.json");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, r#"{ "username": "user" }"#).unwrap();
        let cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(&launch).unwrap();
        codemason_config::Config::set_config_write_target(Some(explicit.clone()));
        let own = |folder: &Path| {
            codemason_config::Config::load_own(folder).map(|c| c.username.unwrap_or_default())
        };
        let found = [own(&project), own(&bare), own(&launch)].map(Result::unwrap);
        // SAFETY: serialised and restored by the caller.
        unsafe { std::env::set_var("CODEMASON_CONFIG", &explicit) };
        let overridden = own(&project);
        codemason_config::Config::set_config_write_target(None);
        std::env::set_current_dir(cwd).unwrap();

        assert_eq!(found, ["project", "user", "launch"]);
        assert_eq!(overridden.unwrap(), "explicit", "as `load_for` does");
        assert!(
            !bare.join(".codemason").exists(),
            "nothing is written there"
        );
    });
}

#[test]
#[serial_test::serial]
fn load_own_names_a_file_it_cannot_use() {
    let root = fixture("own_broken");
    with_isolated_env(&root, || {
        write_project_config(&root, "{ not json");
        let error = codemason_config::Config::load_own(&root).unwrap_err();
        let file = root.join(".codemason").join("codemason.json");
        let file = file.display().to_string();
        assert!(format!("{error:#}").contains(&file), "{error:#}");

        // Not a missing file: its deny rules would be left out in silence.
        #[cfg(unix)]
        {
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&file, &file).unwrap();
            let error = codemason_config::Config::load_own(&root).unwrap_err();
            assert!(format!("{error:#}").contains(&file), "{error:#}");
        }
    });
}
