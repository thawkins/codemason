//! The windows that a person shares, and who may look at them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::desk::helper::{Helper, Lines};
use codemason_agent::desk::{Desk, DeskCapture, LookError};
use codemason_storage::storage::{SessionKind, Storage};
use codemason_types::desk::{Action, Answer, Ask, Reply, Request};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream};

/// Windows made up in memory; the picture is what the test put there.
#[derive(Default)]
struct Fake {
    windows: Mutex<HashMap<u32, Option<Vec<u8>>>>,
    last: Mutex<u32>,
    ended: Mutex<bool>,
}

#[async_trait::async_trait]
impl DeskCapture for Fake {
    async fn add(&self) -> Result<Option<u32>> {
        let mut last = self.last.lock().unwrap();
        *last += 1;
        self.windows.lock().unwrap().insert(*last, Some(vec![1]));
        Ok(Some(*last))
    }
    async fn look(&self, window: u32) -> Result<Option<Vec<u8>>> {
        Ok(self.windows.lock().unwrap()[&window].clone())
    }
    async fn stop(&self, window: u32) -> Result<()> {
        self.windows.lock().unwrap().remove(&window);
        Ok(())
    }
    fn is_open(&self, window: u32) -> bool {
        self.windows.lock().unwrap().contains_key(&window)
    }
    async fn end(&self) {
        self.windows.lock().unwrap().clear();
        *self.ended.lock().unwrap() = true;
    }
}

fn desk() -> (Arc<Fake>, Desk) {
    let fake = Arc::new(Fake::default());
    (Arc::clone(&fake), Desk::new(fake))
}

fn names(desk: &Desk) -> Vec<String> {
    desk.windows().into_iter().map(|it| it.name).collect()
}

#[tokio::test]
async fn names_are_unique() {
    let (_, desk) = desk();
    let first = desk.add().await.unwrap().unwrap();
    let second = desk.add().await.unwrap().unwrap();
    assert_eq!(names(&desk), ["Window 1", "Window 2"]);
    assert!(desk.rename(first.id, "  Browser "));
    assert!(desk.rename(second.id, "browser"));
    assert_eq!(names(&desk), ["Browser", "browser 2"]);
    // Its own name is no other window's.
    assert!(desk.rename(second.id, "browser 2"));
    assert_eq!(names(&desk), ["Browser", "browser 2"]);
    for bad in ["", "  ", "a\nb", &"x".repeat(61)] {
        assert!(!desk.rename(first.id, bad), "{bad:?}");
    }
    assert!(!desk.rename(99, "Other"));
    // The name that a new window would get is taken.
    assert!(desk.rename(first.id, "Window 3"));
    desk.add().await.unwrap();
    assert_eq!(names(&desk), ["Window 3", "browser 2", "Window 4"]);
}

#[tokio::test]
async fn a_look_finds_the_window_by_its_name() {
    let (fake, desk) = desk();
    assert_eq!(desk.look("Browser").await, Err(LookError::NoWindows));
    let window = desk.add().await.unwrap().unwrap();
    desk.rename(window.id, "Browser");
    assert_eq!(desk.look("Browser").await, Ok(Some(vec![1])));
    // Permission rules go by the name as it is written in the call.
    assert!(desk.look("browser").await.is_err());
    assert_eq!(
        desk.look("Editor").await,
        Err(LookError::Unknown {
            names: vec!["Browser".into()]
        })
    );
    fake.windows.lock().unwrap().insert(window.id, None);
    assert_eq!(desk.look("Browser").await, Ok(None));
}

#[tokio::test]
async fn a_closed_window_leaves_the_list() {
    let (fake, desk) = desk();
    let window = desk.add().await.unwrap().unwrap();
    fake.windows.lock().unwrap().remove(&window.id);
    assert_eq!(desk.look("Window 1").await, Err(LookError::Closed));
    assert_eq!(desk.windows(), []);
    assert_eq!(desk.look("Window 1").await, Err(LookError::NoWindows));
}

/// The chip lists the windows all the time, so a window is out of the list long
/// before a model looks at it again.
#[tokio::test]
async fn a_look_at_a_window_that_was_closed_says_so() {
    let (fake, desk) = desk();
    let window = desk.add().await.unwrap().unwrap();
    desk.add().await.unwrap();
    fake.windows.lock().unwrap().remove(&window.id);
    assert_eq!(names(&desk), ["Window 2"]);
    assert_eq!(desk.look("Window 1").await, Err(LookError::Closed));

    // One that the person has stopped was not closed.
    let second = desk.windows()[0].id;
    desk.stop(second).await;
    assert_eq!(desk.look("Window 2").await, Err(LookError::NoWindows));
}

#[tokio::test]
async fn stopping_ends_the_capture() {
    let (fake, desk) = desk();
    let first = desk.add().await.unwrap().unwrap();
    desk.add().await.unwrap();
    desk.stop(first.id).await;
    assert_eq!(names(&desk), ["Window 2"]);
    assert!(!fake.is_open(first.id));
    desk.stop_all().await;
    assert_eq!(desk.windows(), []);
    assert!(*fake.ended.lock().unwrap());
}

/// The other end of a helper: what it read and where it answers.
type Ends = Arc<Mutex<Vec<(DuplexStream, DuplexStream)>>>;

/// A helper that speaks with the test instead of a program.
fn helper() -> (Helper, Ends) {
    let ends = Ends::default();
    let kept = Arc::clone(&ends);
    let helper = Helper::with_start(Box::new(move || {
        let (ours_in, theirs_in) = tokio::io::duplex(4096);
        let (theirs_out, ours_out) = tokio::io::duplex(4096);
        kept.lock().unwrap().push((theirs_in, theirs_out));
        Ok(Lines {
            input: Box::new(ours_in),
            output: Box::new(ours_out),
            child: None,
        })
    }));
    (helper, ends)
}

/// The "reply" of a helper that says nothing.
const SILENCE: Reply = Reply::Ready { supported: true };

/// Answers each request with `reply`, after `ready`; ends when that gives nothing.
fn answer_with(
    ends: &Ends,
    reply: impl Fn(Request) -> Option<Reply> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let ends = Arc::clone(ends);
    tokio::spawn(async move {
        let (input, mut output) = loop {
            let end = ends.lock().unwrap().pop();
            if let Some(end) = end {
                break end;
            }
            tokio::task::yield_now().await;
        };
        let mut say = async |id, reply| {
            let line = serde_json::to_string(&Answer { id, reply }).unwrap() + "\n";
            output.write_all(line.as_bytes()).await.unwrap();
        };
        say(None, Reply::Ready { supported: true }).await;
        let mut lines = BufReader::new(input).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            let ask: Ask = serde_json::from_str(&line).unwrap();
            match reply(ask.request) {
                Some(Reply::Closed { window }) => {
                    say(None, Reply::Closed { window }).await;
                    say(Some(ask.id), Reply::Stopped).await;
                }
                Some(SILENCE) => {}
                Some(reply) => say(Some(ask.id), reply).await,
                None => return,
            }
        }
    })
}

#[tokio::test]
async fn the_helper_is_asked_and_its_answers_are_understood() {
    let (helper, ends) = helper();
    answer_with(&ends, |request| {
        Some(match request {
            Request::Add => Reply::Added { window: 1 },
            Request::Look { .. } => Reply::Picture { png: "AQI=".into() },
            // It says by itself that the window is gone.
            Request::Stop { window } => Reply::Closed { window },
            // Acting is not part of the capture trait, so this helper is never asked.
            Request::Act { .. } => Reply::Acted,
        })
    });
    let window = helper.add().await.unwrap().unwrap();
    assert!(helper.is_open(window));
    assert_eq!(helper.look(window).await.unwrap(), Some(vec![1, 2]));
    helper.stop(window).await.unwrap();
    assert!(!helper.is_open(window));
}

#[tokio::test]
async fn a_cancelled_choice_and_an_empty_picture_are_no_errors() {
    let (helper, ends) = helper();
    answer_with(&ends, |request| {
        Some(match request {
            Request::Add => Reply::Cancelled,
            _ => Reply::Empty,
        })
    });
    assert_eq!(helper.add().await.unwrap(), None);
}

#[tokio::test]
async fn a_helper_that_dies_empties_the_list_and_the_next_one_starts_anew() {
    let (helper, ends) = helper();
    answer_with(&ends, |request| {
        (request == Request::Add).then_some(Reply::Added { window: 1 })
    });
    let old = helper.add().await.unwrap().unwrap();
    assert!(helper.look(old).await.is_err());
    assert!(!helper.is_open(old));

    // The new program counts from 1 again; the old window must not come back.
    answer_with(&ends, |_| Some(Reply::Added { window: 1 }));
    let new = helper.add().await.unwrap().unwrap();
    assert_ne!(new, old);
    assert!(helper.is_open(new) && !helper.is_open(old));
}

#[tokio::test(start_paused = true)]
async fn a_helper_that_does_not_answer_is_given_up() {
    let (helper, ends) = helper();
    let before = tokio::time::Instant::now();
    assert!(
        helper.add().await.is_err(),
        "it never said that it is ready"
    );
    assert!(before.elapsed() < Duration::from_secs(60));
    drop(ends);

    let (helper, ends) = self::helper();
    answer_with(&ends, |request| {
        Some(match request {
            Request::Add => Reply::Added { window: 1 },
            _ => SILENCE,
        })
    });
    let window = helper.add().await.unwrap().unwrap();
    let before = tokio::time::Instant::now();
    assert!(helper.look(window).await.is_err());
    assert!(before.elapsed() < Duration::from_secs(60));
}

/// What was sent to the desktop goes on in the program, so a program that does not say
/// that it is done is ended: nothing else may act while it still could.
#[tokio::test(start_paused = true)]
async fn a_helper_that_does_not_finish_an_action_is_ended() {
    let (helper, ends) = helper();
    let program = answer_with(&ends, |request| {
        Some(match request {
            Request::Add => Reply::Added { window: 1 },
            _ => SILENCE,
        })
    });
    let window = helper.add().await.unwrap().unwrap();
    let key = Action::Key { name: "Tab".into() };
    let error = helper.act(window, &key).await.unwrap_err().to_string();
    assert!(error.contains("was ended"), "{error}");
    assert!(!helper.is_open(window));
    drop(program);
}

#[tokio::test]
async fn a_desktop_without_capture_says_so() {
    let (helper, ends) = helper();
    let ends = Arc::clone(&ends);
    tokio::spawn(async move {
        let mut end = loop {
            let end = ends.lock().unwrap().pop();
            if let Some(end) = end {
                break end;
            }
            tokio::task::yield_now().await;
        };
        let line = r#"{"id":null,"is":"ready","supported":false}"#;
        end.1.write_all(line.as_bytes()).await.unwrap();
        end.1.write_all(b"\n").await.unwrap();
    });
    let error = helper.add().await.unwrap_err().to_string();
    assert!(error.contains("does not let programs capture"), "{error}");
}

#[tokio::test]
async fn a_missing_helper_says_how_to_get_it() {
    let dir = crate::test_temp_dir().unwrap();
    let helper = Helper::at(dir.path().join("cdmn-desk"));
    let error = helper.add().await.unwrap_err().to_string();
    assert!(error.contains("cdmn-desk"), "{error}");
    assert!(error.contains("cargo build -p codemason-desk"), "{error}");
}

/// A program that hangs does not notice that its input ends.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn ending_the_capture_also_ends_a_program_that_hangs() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = crate::test_temp_dir().unwrap();
    let program = dir.path().join("cdmn-desk");
    let script = format!(
        "#!/bin/sh\necho $$ > '{}/pid'\n\
         echo '{{\"id\":null,\"is\":\"ready\",\"supported\":true}}'\nexec sleep 60\n",
        dir.path().display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();

    let helper = Arc::new(Helper::at(program));
    let choosing = tokio::spawn({
        let helper = Arc::clone(&helper);
        async move { helper.add().await }
    });
    let mut pid = String::new();
    for _ in 0..500 {
        pid = std::fs::read_to_string(dir.path().join("pid")).unwrap_or_default();
        if pid.ends_with('\n') {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let process = std::path::Path::new("/proc").join(pid.trim());
    assert!(process.join("stat").exists());
    // Long enough for the first line to be read.
    tokio::time::sleep(Duration::from_millis(300)).await;
    helper.end().await;
    let ended = tokio::time::timeout(Duration::from_secs(5), choosing).await;
    assert!(ended.expect("nobody waits any more").unwrap().is_err());
    for _ in 0..500 {
        if !process.join("stat").exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the program goes on");
}

/// A program that is ready, never answers, and leaves a file when its input ends.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn ending_the_capture_ends_the_program_also_during_a_choice() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = crate::test_temp_dir().unwrap();
    let (program, ended) = (dir.path().join("cdmn-desk"), dir.path().join("ended"));
    let script = format!(
        "#!/bin/sh\necho '{{\"id\":null,\"is\":\"ready\",\"supported\":true}}'\n\
         while read -r line; do echo \"$line\" >> '{0}/asked'; done\ntouch '{0}/ended'\n",
        dir.path().display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();

    let helper = Arc::new(Helper::at(program));
    let choosing = tokio::spawn({
        let helper = Arc::clone(&helper);
        async move { helper.add().await }
    });
    let wait_for = async |path: &std::path::Path| {
        for _ in 0..500 {
            if path.exists() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    };
    assert!(wait_for(&dir.path().join("asked")).await);
    helper.end().await;
    assert!(wait_for(&ended).await, "the program goes on");
    assert!(choosing.await.unwrap().is_err());
}

/// Storage with a session of each kind below `parent`.
fn session(storage: &Storage, id: &str, parent: Option<&str>, kind: SessionKind) {
    storage
        .create_session_with(id, "/tmp/project", parent, kind)
        .unwrap();
}

#[test]
fn a_chat_of_the_app_and_what_it_starts_may_look() {
    let (_, desk) = desk();
    let storage = Storage::open_in_memory().unwrap();
    session(&storage, "chat", None, SessionKind::Interactive);
    session(&storage, "agent", Some("chat"), SessionKind::Subagent);
    session(&storage, "flow", Some("agent"), SessionKind::Workflow);
    session(&storage, "step", Some("flow"), SessionKind::Subagent);
    for id in ["chat", "agent", "flow", "step"] {
        assert!(
            !desk.may_look(id, &storage),
            "{id} before the app opened it"
        );
    }
    desk.watch("chat");
    for id in ["chat", "agent", "flow", "step"] {
        assert!(desk.may_look(id, &storage), "{id}");
    }
    assert!(!desk.may_look("unknown", &storage));

    // A turn from outside the app takes it away, also from what it started.
    desk.unwatch("chat");
    for id in ["chat", "agent", "flow", "step"] {
        assert!(!desk.may_look(id, &storage), "{id}");
    }
}

#[test]
fn a_job_and_what_it_starts_may_not_look() {
    let (_, desk) = desk();
    let storage = Storage::open_in_memory().unwrap();
    for (job, kind) in [
        ("run", SessionKind::ScheduledRun),
        ("job", SessionKind::Scheduled),
    ] {
        session(&storage, job, None, kind);
        let (flow, step) = (format!("{job}-flow"), format!("{job}-step"));
        session(&storage, &flow, Some(job), SessionKind::Workflow);
        session(&storage, &step, Some(&flow), SessionKind::Subagent);
        // Also when the person has opened its session in the app.
        desk.watch(job);
        for id in [job, &flow, &step] {
            assert!(!desk.may_look(id, &storage), "{id}");
        }
    }
}

#[test]
fn a_fork_does_not_inherit_the_right_to_look() {
    let (_, desk) = desk();
    let storage = Storage::open_in_memory().unwrap();
    session(&storage, "chat", None, SessionKind::Interactive);
    session(&storage, "fork", Some("chat"), SessionKind::Interactive);
    desk.watch("chat");
    assert!(!desk.may_look("fork", &storage));
}

#[test]
fn sessions_that_name_each_other_as_parent_end() {
    let (_, desk) = desk();
    let storage = Storage::open_in_memory().unwrap();
    session(&storage, "a", Some("a"), SessionKind::Subagent);
    assert!(!desk.may_look("a", &storage));
}
