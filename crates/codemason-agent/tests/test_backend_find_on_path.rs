//! `backend::detection::find_on_path`, the one PATH lookup the container
//! backend and runtime detection share. On Windows it must try the `PATHEXT`
//! suffixes: the backend's old bare-name lookup never matched `docker.exe`, so
//! a detected runtime was reported missing at provisioning.

#![allow(unsafe_code)]

use codemason_agent::backend::detection::{command_on_path, find_on_path};

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(format!("find_on_path_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn test_find_on_path_finds_the_platform_binary_name() {
    let _env = crate::global_env_lock();
    let dir = scratch_dir();
    let file_name = if cfg!(windows) {
        "fakeruntime.exe"
    } else {
        "fakeruntime"
    };
    std::fs::write(dir.join(file_name), "").expect("fake binary");

    let original = std::env::var_os("PATH");
    // SAFETY: process-global mutation, serialised by `global_env_lock`.
    unsafe { std::env::set_var("PATH", &dir) };
    let found = find_on_path("fakeruntime");
    let on_path = command_on_path("fakeruntime");
    let missing = find_on_path("no-such-runtime");
    // SAFETY: restore before asserting, still under the lock.
    unsafe {
        match &original {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: best-effort scratch cleanup

    let found = found.expect("the fake runtime resolves");
    assert_eq!(
        found
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_ascii_lowercase),
        Some(file_name.to_string())
    );
    assert!(on_path, "command_on_path agrees with find_on_path");
    assert!(missing.is_none());
}
