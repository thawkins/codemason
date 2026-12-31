//! Values that the `Bash` tool gives a command in its environment.
#![cfg(unix)]

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use codemason_tools_core::bash::{BashTool, state_file_path, with_command_env};
use codemason_tools_core::{CanonicalPathCache, Tool, ToolContext};
use codemason_types::event::EventBus;
use serde_json::json;

/// An item can come from a file name or a web page, so nothing in it may run.
#[tokio::test]
async fn a_command_gets_a_value_as_it_is_and_only_inside_the_scope() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let session = |name: &str| {
        let unique = tmp.path().file_name().expect("name").to_string_lossy();
        format!("{name}{unique}")
    };
    let run = async |session: &str| {
        let ctx = ToolContext {
            session_id: session.to_string(),
            working_dir: tmp.path().to_path_buf(),
            event_bus: Arc::new(EventBus::new(16)),
            read_timestamps: Arc::new(RwLock::new(HashMap::new())),
            canonical_cache: Arc::new(CanonicalPathCache::new()),
            allowed_roots: Vec::new(),
        };
        let input = json!({ "command": r#"printf '<%s>' "$TEST_ITEM""# });
        let output = BashTool.execute(input, &ctx).await.expect("it runs");
        let _ = std::fs::remove_file(state_file_path(session));
        output.content
    };

    let item = "it's \"a\" $(touch x) `touch x`\n; touch x";
    let env = vec![("TEST_ITEM".to_string(), item.to_string())];
    let output = with_command_env(env, run(&session("inside"))).await;
    assert!(output.contains(&format!("<{item}>")), "{output}");
    assert!(!tmp.path().join("x").exists());

    let output = run(&session("outside")).await;
    assert!(output.contains("<>"), "{output}");
}
