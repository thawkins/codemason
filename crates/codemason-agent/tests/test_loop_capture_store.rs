//! Tests of the files from before a `/loop` on disk: they are there before the
//! first change, survive a restart, and go once nobody can roll back to them.

#[path = "support/loop_rig.rs"]
mod loop_rig;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use codemason_agent::session::loop_capture::{
    GitState, LoopCapture, load_capture, remove_capture, save_capture, sweep_captures,
};
use codemason_agent::session::loop_state::LoopSpec;
use codemason_storage::snapshot::Snapshot;
use loop_rig::{NOT_MET, Reply, Rig};
use serde_json::json;

fn capture(files: &[(&str, &[u8])]) -> LoopCapture {
    let files: HashMap<PathBuf, Vec<u8>> = files
        .iter()
        .map(|(path, bytes)| (PathBuf::from(path), bytes.to_vec()))
        .collect();
    LoopCapture {
        snapshot: Some(Snapshot {
            id: "snapshot-1".to_string(),
            session_id: "s1".to_string(),
            message_id: "m1".to_string(),
            files,
            created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("a time"),
        }),
        git: Some(GitState {
            branch: "main".to_string(),
            head: "abc123".to_string(),
        }),
    }
}

/// The files in `dir`.
fn names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).expect("a directory");
    let name = |entry: std::io::Result<std::fs::DirEntry>| {
        let name = entry.expect("an entry").file_name();
        name.to_string_lossy().into_owned()
    };
    entries.map(name).collect()
}

#[test]
fn test_capture_round_trip() {
    let root = crate::test_temp_dir().expect("a directory");
    let dir = root.path().join("loops");
    let files: [(&str, &[u8]); 3] = [
        ("/w/text.rs", b"fn main() {}\n"),
        ("/w/binary", &[0, 159, 146, 150, 255]),
        ("/w/empty", b""),
    ];
    let saved = capture(&files);
    save_capture(&dir, "s1", &saved).expect("saved");
    let read = load_capture(&dir, "s1").expect("read").expect("there");
    assert_eq!(read.git, saved.git);
    let (read, saved) = (
        read.snapshot.expect("files"),
        saved.snapshot.expect("files"),
    );
    assert_eq!(read.files, saved.files);
    assert_eq!(
        (read.id, read.session_id, read.message_id, read.created_at),
        (
            saved.id,
            saved.session_id,
            saved.message_id,
            saved.created_at
        )
    );
    assert_eq!(names(&dir), ["s1.json.gz"], "nothing else is left");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::metadata(dir.join("s1.json.gz")).expect("a file");
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
    assert!(load_capture(&dir, "s2").expect("no error").is_none());
    remove_capture(&dir, "s1").expect("removed");
    remove_capture(&dir, "s1").expect("nothing to remove");
    assert!(names(&dir).is_empty());
}

#[test]
fn test_capture_stays_in_its_directory() {
    let root = crate::test_temp_dir().expect("a directory");
    let dir = root.path().join("loops");
    for id in ["../s1", "a/b", "", ".."] {
        assert!(save_capture(&dir, id, &capture(&[])).is_err(), "{id}");
        assert!(load_capture(&dir, id).is_err(), "{id}");
        assert!(remove_capture(&dir, id).is_err(), "{id}");
    }
}

#[test]
fn test_damaged_capture_is_an_error() {
    let dir = crate::test_temp_dir().expect("a directory");
    let bytes: &[u8] = &[7; 5000];
    save_capture(dir.path(), "s1", &capture(&[("/w/a", bytes)])).expect("saved");
    let file = dir.path().join("s1.json.gz");
    let whole = std::fs::read(&file).expect("read");
    std::fs::write(&file, &whole[..whole.len() / 2]).expect("cut");
    assert!(load_capture(dir.path(), "s1").is_err());
    std::fs::write(&file, b"").expect("emptied");
    assert!(load_capture(dir.path(), "s1").is_err());
}

#[test]
fn test_sweep() {
    let dir = crate::test_temp_dir().expect("a directory");
    let now = SystemTime::now();
    let days = |n: u64| now - Duration::from_secs(n * 24 * 60 * 60);
    let age = |name: &str, at: SystemTime| {
        let file = std::fs::File::options()
            .write(true)
            .open(dir.path().join(name))
            .expect("open");
        file.set_modified(at).expect("aged");
    };
    for id in ["over", "offered", "paused"] {
        save_capture(dir.path(), id, &capture(&[])).expect("saved");
    }
    for name in [".tmpHalf", "notes.txt"] {
        std::fs::write(dir.path().join(name), "x").expect("written");
    }
    for name in ["over.json.gz", "paused.json.gz", ".tmpHalf", "notes.txt"] {
        age(name, days(2));
    }
    let keep = HashSet::from(["paused".to_string()]);
    assert_eq!(sweep_captures(dir.path(), &keep, now).expect("swept"), 2);
    let mut left = names(dir.path());
    left.sort();
    assert_eq!(left, ["notes.txt", "offered.json.gz", "paused.json.gz"]);
    let nowhere = dir.path().join("nowhere");
    assert_eq!(sweep_captures(&nowhere, &keep, now).expect("nothing"), 0);
}

fn write(content: &str) -> Reply {
    Reply::Call("Write", json!({"path": "a.txt", "content": content}))
}

/// A session that keeps its files in a directory of its own.
fn rig(agent: &[Reply], checks: &[Option<&'static str>]) -> (Rig, tempfile::TempDir) {
    let rig = Rig::new(&json!({"max_goal_checks": 1}), agent, checks);
    std::fs::write(rig.dir.path().join("a.txt"), "before").expect("a file");
    let kept = crate::test_temp_dir().expect("a directory");
    let store = &rig.processor.loop_store;
    store.set_capture_dir(kept.path().to_path_buf());
    (rig, kept)
}

fn spec() -> LoopSpec {
    let mut spec = LoopSpec::new("general", "all tests pass");
    spec.checkpoints = false;
    spec
}

/// The text of `a.txt` from before the loop, as it is on disk.
fn kept_text(rig: &Rig, kept: &Path) -> Option<String> {
    let capture = load_capture(kept, &rig.session_id).expect("readable")?;
    let files = capture.snapshot?.files;
    let bytes = files.get(&rig.dir.path().join("a.txt"))?;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

#[tokio::test]
async fn test_capture_is_written_before_the_first_change() {
    let (rig, kept) = rig(&[write("after"), Reply::Held("done")], &[]);
    let look = async {
        while rig.agent_requests() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let text = std::fs::read_to_string(rig.dir.path().join("a.txt")).expect("read");
        assert_eq!(text, "after");
        assert_eq!(kept_text(&rig, kept.path()).as_deref(), Some("before"));
        rig.release();
    };
    Box::pin(async { tokio::join!(rig.run(Some(spec())), look) }).await;
}

#[tokio::test]
async fn test_capture_goes_with_its_loop() {
    // Accepted.
    let (accepted, kept) = rig(&[write("after")], &[]);
    accepted.run(Some(spec())).await;
    assert_eq!(names(kept.path()).len(), 1, "the offer is open");
    let id = &accepted.session_id;
    assert!(accepted.processor.rollback_loop(id).await.expect("ok"));
    assert!(names(kept.path()).is_empty());

    // Declined.
    let (declined, kept) = rig(&[write("after")], &[]);
    declined.run(Some(spec())).await;
    let id = &declined.session_id;
    declined.processor.clear_loop_capture(id).await;
    assert!(names(kept.path()).is_empty());

    // Nothing was changed.
    let (idle, kept) = rig(&[], &[]);
    idle.run(Some(spec())).await;
    assert!(names(kept.path()).is_empty());

    // Paused.
    let (paused, kept) = rig(&[write("after")], &[Some(NOT_MET)]);
    paused.run(Some(spec())).await;
    assert_eq!(kept_text(&paused, kept.path()).as_deref(), Some("before"));
    // Its session is deleted.
    paused
        .processor
        .loop_store
        .forget_session(&paused.session_id);
    assert!(names(kept.path()).is_empty());
}

/// Declining dropped the files of every session.
#[tokio::test]
async fn test_declining_keeps_other_sessions() {
    let (rig, kept) = rig(&[write("after")], &[]);
    rig.run(Some(spec())).await;
    rig.processor.clear_loop_capture("another").await;
    assert_eq!(names(kept.path()).len(), 1);
    let id = &rig.session_id;
    assert!(rig.processor.rollback_loop(id).await.expect("ok"));
    let text = std::fs::read_to_string(rig.dir.path().join("a.txt")).expect("read");
    assert_eq!(text, "before");
}

/// An archived session can be restored, and its loop resumed.
#[tokio::test]
async fn test_sweep_keeps_the_files_of_an_archived_session() {
    let (rig, kept) = rig(&[write("after")], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    let storage = rig.processor.session_manager.storage();
    storage.archive_session(&rig.session_id).expect("archived");
    let file = kept.path().join(format!("{}.json.gz", rig.session_id));
    let old = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
    let opened = std::fs::File::options().write(true).open(&file);
    opened.expect("open").set_modified(old).expect("aged");
    let store = &rig.processor.loop_store;
    assert_eq!(store.sweep_captures(storage).expect("swept"), 0);
    assert!(file.exists());
}
