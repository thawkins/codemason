//! The `Bash` tool saves the folder and the exported variables a session's
//! command ended with, and starts the session's next command with them.
//!
//! They are saved in a file the next command sources, so a folder name must
//! survive the shell: a space used to cut the path short, and `;` or `$(...)` in
//! a name ran as a command. A command's own `cd` and `export` used to be lost,
//! because it ran in a child shell.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use codemason_tools_core::bash::{BashTool, state_file_path};
use codemason_tools_core::{CanonicalPathCache, Tool, ToolContext};
use codemason_types::event::{Event, EventBus};
use serde_json::json;

/// Removes a session's state file, also when an assertion fails.
struct StateFile(String);

impl Drop for StateFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run `command` for `session_id`, started in `dir`. Returns the tool's output
/// and the folder reported in the `ShellCwdChanged` event.
async fn run(session_id: &str, dir: &Path, command: &str) -> (String, String) {
    let event_bus = Arc::new(EventBus::new(16));
    let mut events = event_bus.subscribe();
    let ctx = ToolContext {
        session_id: session_id.to_string(),
        working_dir: dir.to_path_buf(),
        event_bus,
        read_timestamps: Arc::new(RwLock::new(HashMap::new())),
        canonical_cache: Arc::new(CanonicalPathCache::new()),
        allowed_roots: vec![dir.to_path_buf()],
    };
    let output = BashTool
        .execute(json!({ "command": command }), &ctx)
        .await
        .expect("the command runs");
    loop {
        if let Event::ShellCwdChanged { cwd, .. } = events.try_recv().expect("folder event") {
            return (output.content, cwd);
        }
    }
}

/// A command run in a folder called `name` must leave the session there, and
/// nothing in the name may run as a command.
async fn assert_folder_is_restored(name: &str) {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let folder = tmp.path().join(name);
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir(&folder).expect("create folder");
    std::fs::create_dir(&elsewhere).expect("create elsewhere");
    // The state file is shared by session id, so each test has its own.
    let unique = tmp.path().file_name().expect("name").to_string_lossy();
    let session_id = format!("test-saved-folder-{unique}");
    let _state = StateFile(state_file_path(&session_id));

    let (_, saved) = run(&session_id, &folder, "pwd").await;
    let (output, restored) = run(&session_id, &elsewhere, "pwd").await;

    let end = format!("/{name}");
    assert!(saved.ends_with(&end), "event after saving: {saved:?}");
    assert!(output.ends_with(&format!("{end}\n")), "pwd: {output:?}");
    assert_eq!(restored, saved, "event after restoring");
    assert!(
        !elsewhere.join("ran").exists(),
        "part of the folder name ran as a command"
    );
}

#[tokio::test]
async fn test_bash_saved_folder_with_a_space_is_restored() {
    assert_folder_is_restored("some name").await;
}

#[tokio::test]
async fn test_bash_saved_folder_with_shell_characters_is_restored() {
    assert_folder_is_restored("it's; touch ran; $(touch ran) `touch ran` & $HOME").await;
}

/// Windows allows none of these characters in a folder name.
#[cfg(unix)]
#[tokio::test]
async fn test_bash_saved_folder_with_newlines_and_quotes_is_restored() {
    assert_folder_is_restored("'\"a\\b\"\ntouch ran\nCODEMASON_PWD=x'\n").await;
}

/// Run `first` and then `second` in one session, in a folder that holds the
/// folder `some name`. Returns the output of both.
async fn run_two(first: &str, second: &str) -> (String, String) {
    let tmp = crate::test_temp_dir().expect("tempdir");
    std::fs::create_dir(tmp.path().join("some name")).expect("create folder");
    let unique = tmp.path().file_name().expect("name").to_string_lossy();
    let session_id = format!("test-saved-folder-{unique}");
    let _state = StateFile(state_file_path(&session_id));

    let (first, _) = run(&session_id, tmp.path(), first).await;
    let (second, _) = run(&session_id, tmp.path(), second).await;
    (first, second)
}

#[tokio::test]
async fn test_bash_saved_folder_follows_cd() {
    let (_, second) = run_two("cd 'some name'", "pwd").await;
    assert!(second.ends_with("/some name\n"), "{second:?}");
}

#[tokio::test]
async fn test_bash_saved_folder_keeps_exported_variables() {
    let (_, second) = run_two("export GREETING='a \"b\" $c'", "echo \"[$GREETING]\"").await;
    assert!(second.ends_with("[a \"b\" $c]\n"), "{second:?}");
}

/// `exit` ends the command before anything after it can run.
#[tokio::test]
async fn test_bash_saved_folder_follows_cd_before_exit() {
    let (first, second) = run_two("cd 'some name'; exit 3", "pwd").await;
    assert!(first.contains("Exit code: 3"), "{first:?}");
    assert!(second.ends_with("/some name\n"), "{second:?}");
}

/// The command's shell options must neither stop the saving nor print it.
#[tokio::test]
async fn test_bash_saved_folder_follows_cd_with_strict_options() {
    let (first, second) = run_two("set -eux; cd 'some name'; false; echo no", "pwd").await;
    assert!(first.contains("Exit code: 1"), "{first:?}");
    assert!(first.ends_with("+ false\n"), "saving was traced: {first:?}");
    assert!(second.ends_with("/some name\n"), "{second:?}");
}

/// The command's own `EXIT` trap runs, and does not replace the saving.
#[tokio::test]
async fn test_bash_saved_folder_follows_cd_with_an_exit_trap() {
    let (first, second) = run_two("trap 'echo bye' EXIT; cd 'some name'", "pwd").await;
    assert!(first.ends_with("bye\n"), "{first:?}");
    assert!(second.ends_with("/some name\n"), "{second:?}");
}

/// The command shares a shell with the wrapper, so names it uses must not
/// change where the wrapper saves, nor be changed by the wrapper.
#[tokio::test]
async fn test_bash_saved_folder_ignores_the_commands_own_variables() {
    let (_, second) = run_two(
        "export STATE_FILE=mine SCRIPT_FILE=mine EXIT_CODE=mine; cd 'some name'",
        "pwd; echo $STATE_FILE $SCRIPT_FILE $EXIT_CODE",
    )
    .await;
    assert!(
        second.ends_with("/some name\nmine mine mine\n"),
        "{second:?}"
    );
}
