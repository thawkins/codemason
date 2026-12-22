//! The `Bash` tool saves the folder a session's command ran in and starts the
//! session's next command there. The folder is saved in a file the next command
//! sources, so its name must survive the shell: a space used to cut the path
//! short, and `;` or `$(...)` in a name ran as a command.
//!
//! The first command starts in the folder under test instead of using `cd`: the
//! tool runs a command in a child shell, so its `cd` does not reach the saved
//! folder.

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

/// Run `pwd` for `session_id`, started in `dir`. Returns the tool's output and
/// the folder reported in the `ShellCwdChanged` event.
async fn pwd(session_id: &str, dir: &Path) -> (String, String) {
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
        .execute(json!({ "command": "pwd" }), &ctx)
        .await
        .expect("pwd runs");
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

    let (_, saved) = pwd(&session_id, &folder).await;
    let (output, restored) = pwd(&session_id, &elsewhere).await;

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
