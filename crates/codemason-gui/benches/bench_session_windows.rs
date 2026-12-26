//! What sessions in windows of their own cost, with transcripts of 1,000
//! messages (text, code blocks and tool calls) that show their end.
//!
//! `shell/*` is a frame of the app, over the real `Shell` and one `App`: the
//! main window with a session of its own, and up to four session windows. One
//! iteration takes the event of the agent out of the channel, runs `logic`,
//! draws the main window, and then every session window, with the swap of its
//! session. That is more than one frame of the desktop, which draws each window
//! by itself. While streaming, 40 characters arrive for the first window's
//! session in each frame. The time between two frames is waited out and not
//! counted, because a view renders a streamed reply only every 33 ms: so each
//! frame is one of the dearest. After criterion's figure, the median, the 95th
//! percentile and the slowest of all frames are printed.
//!
//! The streamed reply is rendered as a whole each time, so the cost of a frame
//! grows with it. In `*_streaming` it is cut back once it has grown by
//! `STREAM_LIMIT` (4,000 bytes), so those figures are for a reply of an ordinary
//! length. `*_long_reply` is the same with a reply that is already about 32 KB long.
//!
//! The figures contain the accessibility tree, which the harness of the tests
//! needs and the app builds only for a screen reader. They leave out
//! tessellation and painting.
//!
//! `transcripts/*` is a frame of the transcripts only, without the `Shell`.
//!
//! `layers/*` is the copy of the layer list that `TranscriptSelection` takes in
//! every pass with a transcript. `open/*` is the opening of a session window,
//! which reads the file names of the project and starts git. The files are in the
//! cache of the system.

#![allow(missing_docs)]

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::message::MessagePart;
use codemason_app_core::app::{App, SessionView};
use codemason_app_core::message_lines::MESSAGE_STREAM_MIN_INTERVAL;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};

#[path = "../tests/support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "../tests/support/mod.rs"]
mod support;

use rig::{Rig, STEP, change, open_sessions};
use support::session_windows::{DELTA, STREAM_LIMIT, SessionWindows, transcript};

/// The messages of each session.
const MESSAGES: usize = 1000;

/// The length of a long reply, in bytes.
const LONG_REPLY: usize = 32 * 1024;

/// The files of the project whose window is opened: the most that the `@` menu
/// offers.
const FILES: usize = 10_000;

// What `tests/support` takes from the root of the test binary.
fn global_env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn scratch_tempdir(prefix: &str) -> tempfile::TempDir {
    let root = codemason_app_core::app::workspace_scratch_dir();
    std::fs::create_dir_all(&root).expect("scratch root");
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&root)
        .expect("scratch dir")
}

/// The app with some sessions in windows of their own.
struct WholeApp {
    rig: Rig,
    /// The session that streams: that of the first window, or the selected one
    /// when there is no window.
    streaming: String,
    windows: Vec<WindowKey>,
    /// The length that its last reply is cut back to.
    base_len: usize,
}

impl WholeApp {
    /// `count` of five sessions have a window. The last one is selected.
    fn new(count: usize) -> Self {
        let mut rig = rig::rig();
        let ids = open_sessions(&mut rig, ["a", "b", "c", "d", "e"]);
        let streaming = ids[if count == 0 { 4 } else { 0 }].clone();
        change(&mut rig, ids.each_ref(), |view, id| {
            view.messages = transcript(id, MESSAGES);
            view.is_processing = id == streaming;
        });
        let windows = ids[..count].iter().map(|id| rig.tear_off_session(id));
        let windows = windows.collect();
        let mut this = Self {
            rig,
            streaming,
            windows,
            base_len: 0,
        };
        this.base_len = this.reply_len();
        this.rig.steps(10);
        for window in &this.windows {
            let shows_end = this
                .rig
                .windows
                .has_label_with(viewport_id(window), "Step 999");
            assert!(shows_end, "{window:?} shows its end");
        }
        this
    }

    /// Let the last reply be as long as [`LONG_REPLY`]: its own text again and again.
    fn lengthen_reply(&mut self) {
        let times = LONG_REPLY / self.reply_len();
        self.change_reply(|text| *text = vec![text.as_str(); times].join("\n\n"));
        self.base_len = self.reply_len();
        self.rig.steps(10);
    }

    /// The length of the last text of the session that streams.
    fn reply_len(&self) -> usize {
        rig::view(&self.rig, &self.streaming, |view| {
            let message = view.messages.last();
            match message.and_then(|message| message.parts.last()) {
                Some(MessagePart::Text { text }) => text.len(),
                _ => panic!("the last message ends in text"),
            }
        })
    }

    /// Change the last text of the session that streams.
    fn change_reply(&mut self, change: impl FnOnce(&mut String)) {
        let mut app = self.rig.app_mut();
        // `None` when it is the selected one, which has no window here.
        let entered = app.enter_session(&self.streaming);
        let message = app.session.messages.last_mut();
        if let Some(MessagePart::Text { text }) = message.and_then(|it| it.parts.last_mut()) {
            change(text);
        }
        if let Some(entered) = entered {
            app.leave_session(entered);
        }
    }

    /// Let 40 characters arrive, which the next frame handles.
    fn stream(&mut self) {
        if self.reply_len() > self.base_len + STREAM_LIMIT {
            let length = self.base_len;
            self.change_reply(|text| text.truncate(length));
        }
        let sent = self.rig.agent.send(Event::TextDelta {
            session_id: self.streaming.clone(),
            text: DELTA.to_string(),
        });
        sent.expect("the window listens");
    }

    /// The main window, then every session window.
    fn frame(&mut self) {
        self.rig.harness.step();
        self.rig.windows.draw_waiting(&self.rig.harness.ctx, STEP);
    }

    /// How often each session window was drawn.
    fn frames(&self) -> Vec<usize> {
        let ids = self.windows.iter().map(viewport_id);
        ids.map(|id| self.rig.windows.frames(id)).collect()
    }
}

/// Print how the single times are spread.
fn print_spread(name: &str, mut times: Vec<Duration>) {
    // None if a filter has left this case out.
    if times.is_empty() {
        return;
    }
    times.sort_unstable();
    let at = |share: usize| times[(times.len() - 1) * share / 100];
    println!(
        "{name}: {} times, median {:.2?}, 95% {:.2?}, slowest {:.2?}",
        times.len(),
        at(50),
        at(95),
        at(100),
    );
}

/// A frame of the app.
fn bench_shell(c: &mut Criterion) {
    let mut group = c.benchmark_group("shell");
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(50);
    // Of counted time: the waits come on top.
    group.warm_up_time(Duration::from_millis(200));
    group.measurement_time(Duration::from_secs(3));

    for (name, count, is_streaming, is_long) in [
        ("0_streaming", 0, true, false),
        ("1_streaming", 1, true, false),
        ("4_streaming", 4, true, false),
        ("4_unchanged", 4, false, false),
        ("0_long_reply", 0, true, true),
        ("1_long_reply", 1, true, true),
        ("4_long_reply", 4, true, true),
    ] {
        let mut app = WholeApp::new(count);
        if is_long {
            app.lengthen_reply();
        }
        let mut times = Vec::new();
        group.bench_function(name, |b| {
            b.iter_custom(|count| {
                let mut total = Duration::ZERO;
                for _ in 0..count {
                    std::thread::sleep(MESSAGE_STREAM_MIN_INTERVAL);
                    if is_streaming {
                        app.stream();
                    }
                    let (length, frames) = (app.reply_len(), app.frames());
                    let start = Instant::now();
                    app.frame();
                    let time = start.elapsed();
                    total += time;
                    times.push(time);
                    let is_longer = app.reply_len() != length;
                    assert_eq!(is_longer, is_streaming, "the text has arrived");
                    let drawn = app.frames().into_iter().zip(frames);
                    assert!(drawn.into_iter().all(|(now, before)| now > before));
                }
                total
            });
        });
        print_spread(name, times);
    }
    group.finish();
}

/// A frame of the transcripts only, one after the other without a pause.
fn bench_transcripts(c: &mut Criterion) {
    let mut group = c.benchmark_group("transcripts");
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(50);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(5));

    for (name, count, is_streaming) in [
        ("1_streaming", 1, true),
        ("4_streaming", 4, true),
        ("4_idle", 4, false),
    ] {
        let mut windows = SessionWindows::new(count, MESSAGES);
        group.bench_function(name, |b| {
            b.iter(|| {
                if is_streaming {
                    windows.stream(0);
                }
                windows.frame();
            });
        });
    }
    group.finish();
}

/// The copy that `note_layers` takes, which is private: the same two values, of
/// the window that was drawn last.
fn bench_layers(c: &mut Criterion) {
    let mut app = WholeApp::new(4);
    let mut group = c.benchmark_group("layers");
    for name in ["main_window", "session_window"] {
        app.rig.harness.step();
        if name == "session_window" {
            app.rig.windows.draw_waiting(&app.rig.harness.ctx, STEP);
        }
        let ctx = &app.rig.harness.ctx;
        let count = ctx.memory(|m| m.areas().visible_layer_ids().len());
        println!("{name}: {count} layers");
        group.bench_function(name, |b| {
            b.iter(|| ctx.memory(|m| Box::new((m.areas().clone(), m.to_global.clone()))));
        });
    }
    group.finish();
}

/// A git repository with [`FILES`] files in 100 folders.
fn project() -> tempfile::TempDir {
    let dir = scratch_tempdir("bench-project-");
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(dir.path())
        .status();
    assert!(init.expect("git").success());
    for folder in 0..100 {
        let folder = dir.path().join(format!("folder_{folder}"));
        std::fs::create_dir(&folder).expect("folder");
        for file in 0..FILES / 100 {
            std::fs::write(folder.join(format!("file_{file}.rs")), "").expect("file");
        }
    }
    dir
}

/// Open the window of a session of the project in `dir`, `times` times, and close
/// it. Returns what each opening took in the App, and until the window was drawn.
fn open_and_close(
    rig: &mut Rig,
    dir: &Path,
    id: &str,
    times: u64,
) -> (Vec<Duration>, Vec<Duration>) {
    let (mut opened, mut drawn) = (Vec::new(), Vec::new());
    for turn in 0..times {
        // A change in the folder, so that its files are read again: they are kept
        // for 30 seconds otherwise.
        std::fs::write(dir.join(format!("turn_{}", turn % 2)), "").expect("write");
        std::fs::remove_file(dir.join(format!("turn_{}", turn % 2))).expect("remove");
        let ctx = rig.harness.ctx.clone();
        let start = Instant::now();
        {
            let mut shell = rig.harness.state().shell().borrow_mut();
            shell.tear_off_session(&ctx, id, None);
        }
        opened.push(start.elapsed());
        rig.harness.step();
        rig.windows.draw_waiting(&ctx, STEP);
        drawn.push(start.elapsed());
        let window = viewport_id(WindowKey::Session(id.to_string()));
        assert_eq!(rig.windows.frames(window), 1, "the window is drawn");
        rig.ask_shell(|shell, ctx| shell.bring_session_back(ctx, id));
        assert!(rig.windows.open().is_empty(), "the window is closed");
    }
    (opened, drawn)
}

/// The opening of a window for a session with 1,000 messages.
fn bench_open(c: &mut Criterion) {
    let project = project();
    let other = project.path().canonicalize().expect("folder");
    let mut rig = rig::rig();
    let [_, own] = open_sessions(&mut rig, ["selected", "own"]);
    let own_folder = rig.app().cwd_path.clone();
    let mut id = String::new();
    rig.act(|app: &mut App| {
        app.open_new_session_in(other.clone()).expect("session");
        id = app.session.session_id.clone().expect("id");
    });
    change(&mut rig, [&own, &id], |view: &mut SessionView, id| {
        view.messages = transcript(id, MESSAGES);
    });
    // The main window is in the small project again.
    rig::select(&mut rig, &own);

    let mut group = c.benchmark_group("open");
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(3));
    for (name, folder, id) in [
        ("small_project", &own_folder, &own),
        ("10000_files", &other, &id),
    ] {
        let (mut opened, mut drawn) = (Vec::new(), Vec::new());
        group.bench_function(name, |b| {
            b.iter_custom(|times| {
                let took = open_and_close(&mut rig, folder, id, times);
                let total = took.0.iter().sum();
                opened.extend(took.0);
                drawn.extend(took.1);
                total
            });
        });
        print_spread(&format!("{name}, opened"), opened);
        print_spread(&format!("{name}, opened and drawn"), drawn);
    }
    group.finish();
    // Only what the `@` menu offers shows that the files were read.
    rig.tear_off_session(&id);
    rig.act(|app| {
        let entered = app.enter_session(&id).expect("it has a window");
        let files = app.project_files_cache.as_ref().map(Vec::len);
        assert_eq!(files, Some(FILES), "the files of the project");
        app.leave_session(entered);
    });
}

criterion_group!(
    benches,
    bench_shell,
    bench_transcripts,
    bench_layers,
    bench_open
);
criterion_main!(benches);
