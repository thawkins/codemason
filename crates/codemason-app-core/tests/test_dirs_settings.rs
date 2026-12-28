//! Tests for the root-directory settings behind `Config > Setup > Dirs`: the
//! list the dialog shows and the add that is equivalent to
//! `/dirs add roots <path> --global`, applied without a reload.
//!
//! These tests verify:
//! - the list is every `dirs.allowed_roots` entry the runtime enforces now;
//! - adding a root writes it into the user-global config, keeps the keys the
//!   settings do not own, and changes nothing the second time;
//! - the added root is enforced at once: the runtime directory lists report it
//!   and a folder outside every earlier root opens a session with no `/reload`.

mod support;

use codemason_app_core::status_text;
use codemason_config::dir_lists;

/// A folder outside the launch directory under a fresh temp root.
fn outside_folder(temp: &tempfile::TempDir) -> std::path::PathBuf {
    let folder = temp.path().join("trusted");
    std::fs::create_dir_all(&folder).expect("create folder");
    folder
}

#[test]
fn test_dirs_settings_lists_every_configured_root() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        r#"{"dirs":{"allowed_roots":["/srv/alpha","/srv/beta"]}}"#,
    );
    dir_lists::load_from_config();
    let app = support::make_app();
    assert_eq!(
        app.dirs_settings().allowed_roots,
        vec!["/srv/alpha".to_string(), "/srv/beta".to_string()],
        "the dialog lists every allowed root the runtime enforces"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // no await is held; the env lock pins the roots
async fn test_add_allowed_root_writes_user_config_and_applies_at_once() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        r#"{"username":"alice","dirs":{"allowed_roots":["/srv/one"]}}"#,
    );
    dir_lists::load_from_config();
    let root = outside_folder(&temp);
    let root_text = root.display().to_string();
    let canonical = root.canonicalize().expect("canonical folder");
    let mut app = support::make_app();

    // Outside the launch directory and every configured root: refused.
    app.new_session_in_dir(&root);
    assert!(
        app.status.contains(status_text::OUTSIDE_FOLDERS),
        "a folder outside every permitted root is refused first: {}",
        app.status
    );
    assert_ne!(app.session.directory, canonical);

    app.add_allowed_root(&root_text).expect("the root is added");

    // The user-global file holds the new root and the keys it does not own.
    let global_path = temp.path().join(".config/codemason/codemason.json");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&global_path).expect("read the user config"))
            .expect("parse the user config");
    assert_eq!(
        written["dirs"]["allowed_roots"],
        serde_json::json!(["/srv/one", root_text]),
        "the root is appended to dirs.allowed_roots: {written}"
    );
    assert_eq!(
        written["username"], "alice",
        "a key the settings do not own is kept: {written}"
    );

    // The runtime lists and the next folder check see it at once, no /reload.
    assert!(
        dir_lists::get_allowed_roots().contains(&root_text),
        "/dirs show reports the new root"
    );
    assert_eq!(
        app.dirs_settings().allowed_roots,
        vec!["/srv/one".to_string(), root_text],
        "the Dirs dialog lists the new root"
    );
    app.new_session_in_dir(&root);
    assert_eq!(
        app.session.directory, canonical,
        "the trusted folder opens a session without a reload (status {:?})",
        app.status
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // no await is held; the env lock pins the roots
async fn test_remove_allowed_root_takes_it_back_out_at_once() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(temp.path(), "{}");
    dir_lists::load_from_config();
    let root = outside_folder(&temp);
    let root_text = root.display().to_string();
    let mut app = support::make_app();
    app.add_allowed_root(&root_text).expect("the root is added");
    app.new_session_in_dir(&root);
    assert_eq!(
        app.session.directory,
        root.canonicalize().expect("canonical folder"),
        "the added root is usable first"
    );

    assert!(
        app.remove_allowed_root(&root_text)
            .expect("the root is removed"),
        "the user config held the root"
    );
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(temp.path().join(".config/codemason/codemason.json"))
            .expect("read the user config"),
    )
    .expect("parse the user config");
    assert_eq!(
        written["dirs"]["allowed_roots"],
        serde_json::json!([]),
        "the removed root is gone from dirs.allowed_roots: {written}"
    );
    assert!(
        !dir_lists::get_allowed_roots().contains(&root_text),
        "/dirs show no longer lists the removed root"
    );
    assert!(
        app.dirs_settings().allowed_roots.is_empty(),
        "the dialog no longer lists it"
    );
    // The removed root is refused again on the next folder check, no reload.
    let fresh = support::make_app();
    let mut fresh = fresh;
    fresh.new_session_in_dir(&root);
    assert!(
        fresh.status.contains(status_text::OUTSIDE_FOLDERS),
        "the removed root is refused again at once: {}",
        fresh.status
    );
}

#[test]
fn test_remove_allowed_root_reports_a_root_it_did_not_hold() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        r#"{"dirs":{"allowed_roots":["/srv/one"]}}"#,
    );
    dir_lists::load_from_config();
    let mut app = support::make_app();
    assert!(
        !app.remove_allowed_root("/srv/missing")
            .expect("the update runs"),
        "a root the user config does not hold is reported as not removed"
    );
    assert_eq!(
        app.dirs_settings().allowed_roots,
        vec!["/srv/one"],
        "the other roots are left alone"
    );
}

#[test]
fn test_test_allowed_root_reports_ok_and_a_denylist_block() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        r#"{"dirs":{"denylist":["**/secrets/**"]}}"#,
    );
    dir_lists::load_from_config();
    let app = support::make_app();

    let ok = app.test_allowed_root(&temp.path().display().to_string());
    assert!(
        ok.is_ok() && ok.summary().starts_with("OK"),
        "an ordinary folder passes: {ok:?}"
    );

    // The built-in denylist blocks a system directory that exists on this OS.
    let (blocked_system, pattern) = if cfg!(windows) {
        ("C:/Windows", "C:/Windows/**")
    } else {
        ("/etc", "/etc/**")
    };
    let etc = app.test_allowed_root(blocked_system);
    assert_eq!(etc.blocked_by.as_deref(), Some(pattern));
    assert!(!etc.is_ok(), "a blocked folder is not ok");
    assert!(
        etc.summary().contains(pattern),
        "the summary names the blocking pattern: {}",
        etc.summary()
    );

    // A user denylist pattern under the folder blocks it too.
    let blocked = temp.path().join("secrets");
    std::fs::create_dir_all(&blocked).expect("create folder");
    let user = app.test_allowed_root(&blocked.display().to_string());
    assert_eq!(
        user.blocked_by.as_deref(),
        Some("**/secrets/**"),
        "the user denylist pattern blocks the folder"
    );

    let missing = app.test_allowed_root(&temp.path().join("nope").display().to_string());
    assert!(!missing.exists && !missing.is_ok());
    assert!(
        missing.summary().contains("does not exist"),
        "{}",
        missing.summary()
    );
}

#[test]
fn test_test_allowed_root_reports_a_file_type_denylist_pattern() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global =
        support::GlobalConfigGuard::install(temp.path(), r#"{"dirs":{"denylist":["**/*.pem"]}}"#);
    dir_lists::load_from_config();
    let app = support::make_app();
    let folder = temp.path().display().to_string();

    let pem = app.test_allowed_root(&folder);
    assert_eq!(
        pem.blocked_by.as_deref(),
        Some("**/*.pem"),
        "a denylist aimed at a file type is reported for the folder"
    );
    assert!(
        pem.summary().contains("**/*.pem"),
        "the summary names the blocking pattern: {}",
        pem.summary()
    );
}

#[test]
#[allow(unsafe_code)]
fn test_test_allowed_root_expands_a_bare_tilde_like_the_permission_checks() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(temp.path(), "{}");
    dir_lists::load_from_config();
    let app = support::make_app();
    let previous = std::env::var_os("HOME");
    // env-isolation: the crate-wide env lock is held for the whole test.
    // SAFETY: single-threaded under the crate-wide env lock.
    unsafe { std::env::set_var("HOME", temp.path()) };
    let tested = app.test_allowed_root("~");
    // SAFETY: restoring the value under the same crate-wide env lock.
    unsafe {
        match previous {
            Some(prev) => std::env::set_var("HOME", prev),
            None => std::env::remove_var("HOME"),
        }
    }
    assert!(
        tested.is_ok(),
        "a bare `~` root expands to $HOME as the permission checks do: {tested:?}"
    );
    assert_eq!(
        std::path::Path::new(&tested.path)
            .canonicalize()
            .expect("canonical"),
        temp.path().canonicalize().expect("canonical")
    );
}

#[test]
fn test_add_allowed_root_is_idempotent() {
    let _lock = crate::global_env_lock();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(temp.path(), "{}");
    dir_lists::load_from_config();
    let root = outside_folder(&temp);
    let root_text = root.display().to_string();
    let mut app = support::make_app();

    app.add_allowed_root(&root_text).expect("first add");
    app.add_allowed_root(&root_text).expect("second add");

    assert_eq!(
        app.dirs_settings().allowed_roots,
        vec![root_text],
        "the same folder is listed once"
    );
}

/// With `--config <file>` that file is the whole configuration: the Dirs dialog
/// and `/reload` read it again, and never the user config.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // no await is held; the env lock pins the roots
async fn test_config_flag_file_is_what_the_dialog_and_reload_read() {
    let config = crate::scratch_config_target();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(
        temp.path(),
        r#"{"bash":{"denylist":["user"]},"dirs":{"allowed_roots":["/srv/user"],"denylist":["user/**"]}}"#,
    );
    let write = |deny: &str| {
        let text = serde_json::json!({
            "bash": { "denylist": [deny] },
            "dirs": { "denylist": [format!("{deny}/**")] },
        });
        std::fs::write(&config.path, text.to_string()).expect("the --config file");
    };
    write("first");
    codemason_config::sync_runtime_flags(&codemason_config::Config::load().expect("config"));
    let mut app = support::make_app();
    let root = outside_folder(&temp);
    let root_text = root.display().to_string();
    let denied = |path: &str| dir_lists::get_compiled_denylist().is_match(path);

    app.add_allowed_root(&root_text).expect("the root is added");
    assert_eq!(app.dirs_settings().allowed_roots, [root_text.as_str()]);
    assert!(denied("first/a") && !denied("user/a"));
    app.new_session_in_dir(&root);
    let canonical = root.canonicalize().expect("canonical folder");
    assert_eq!(app.session.directory, canonical, "{}", app.status);

    assert!(app.remove_allowed_root(&root_text).expect("removed"));
    assert_eq!(app.dirs_settings().allowed_roots, [""; 0]);
    assert!(denied("first/a") && !denied("user/a"));

    write("second");
    app.execute_slash_command("/reload config").await;
    assert!(denied("second/a") && !denied("first/a") && !denied("user/a"));
    assert_eq!(codemason_config::bash_lists::get_denylist(), ["second"]);

    // What a command adds for every project survives the reload.
    app.execute_slash_command("/bash add deny third --global")
        .await;
    app.execute_slash_command("/reload config").await;
    assert_eq!(
        codemason_config::bash_lists::get_denylist(),
        ["second", "third"]
    );
    let user = temp.path().join(".config/codemason/codemason.json");
    let user = std::fs::read_to_string(user).expect("the user config");
    assert!(!user.contains("third"), "{user}");
}

/// Makes `dir` the process cwd and restores the old one on drop. The caller
/// holds the env lock.
struct CwdGuard(std::path::PathBuf);

impl CwdGuard {
    fn enter(dir: &std::path::Path) -> Self {
        let previous = std::env::current_dir().expect("cwd");
        // env-isolation: the caller holds the crate-wide env lock.
        std::env::set_current_dir(dir).expect("enter the folder");
        Self(previous)
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        // env-isolation: restores the cwd under the same lock.
        std::env::set_current_dir(&self.0).expect("restore the cwd");
    }
}

/// With `--config <file>` no project config is read, so `/bash` and `/dirs`
/// save to that file also without `--global`.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // no await is held; the env lock pins the roots
async fn test_config_flag_file_takes_list_changes_without_global() {
    let config = crate::scratch_config_target();
    let temp = crate::test_temp_dir().expect("tempdir");
    let _global = support::GlobalConfigGuard::install(temp.path(), "{}");
    let _cwd = CwdGuard::enter(temp.path());
    std::fs::write(&config.path, r#"{"bash":{"denylist":["first"]}}"#).expect("--config file");
    let mut app = support::make_app();
    let denied = |path: &str| dir_lists::get_compiled_denylist().is_match(path);

    for command in [
        "/reload config",
        "/bash add deny second",
        "/dirs add deny private/**",
        "/reload config",
    ] {
        app.execute_slash_command(command).await;
    }
    assert_eq!(
        codemason_config::bash_lists::get_denylist(),
        ["first", "second"]
    );
    assert!(denied("private/a"));
    let shown: Vec<String> = app
        .session
        .messages
        .iter()
        .map(codemason_types::message::Message::text_content)
        .collect();
    let shown = shown.join("\n");
    let file = config.path.display().to_string();
    assert!(shown.contains(&format!("(--config: `{file}`)")), "{shown}");

    for command in [
        "/bash remove deny first",
        "/dirs remove deny private/**",
        "/reload config",
    ] {
        app.execute_slash_command(command).await;
    }
    assert_eq!(codemason_config::bash_lists::get_denylist(), ["second"]);
    assert!(!denied("private/a"));
    assert!(!temp.path().join(".codemason/codemason.json").exists());
}

/// A `--config` file that cannot be read permits no folder, also none of the
/// user config.
#[test]
fn test_broken_config_flag_file_permits_no_other_folder() {
    let config = crate::scratch_config_target();
    let temp = crate::test_temp_dir().expect("tempdir");
    let root = outside_folder(&temp);
    let user = serde_json::json!({ "dirs": { "allowed_roots": [root.display().to_string()] } });
    let _global = support::GlobalConfigGuard::install(temp.path(), &user.to_string());
    std::fs::write(&config.path, "{").expect("the --config file");
    let app = support::make_app();
    app.session_processor.invalidate_config_cache();

    assert!(!app.session_path_permitted(&root));

    std::fs::write(&config.path, user.to_string()).expect("the --config file");
    app.session_processor.invalidate_config_cache();
    assert!(app.session_path_permitted(&root));
}
