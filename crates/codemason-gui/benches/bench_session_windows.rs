//! What a frame costs with several session transcripts in windows of one
//! `egui::Context`: four `MessagesView`s, each with a session of 1,000
//! messages (text, code blocks and tool calls) that shows its end, in a
//! viewport of its own of 720 x 800 points.
//!
//! One iteration is one frame: one pass for each window, tessellation left
//! out. While streaming, it first appends 40 characters to the last reply of
//! the first session, and that reply is rendered in that frame: the dearest
//! frame of a stream, as the app renders it at most every 33 ms.
//!
//! The figures are for the transcripts only, not for a whole frame of the app.
//! They leave out the session swap (app-core time), the rest of each window
//! (prompt, ribbon and other chrome), the event handling around the append, and
//! tessellation. Each window also has an `App` of its own, as app-core has no
//! public way to draw a parked session yet.

#![allow(missing_docs)]

use std::time::Duration;

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};

#[path = "../tests/support/mod.rs"]
mod support;

use support::session_windows::SessionWindows;

// What `tests/support` takes from the root of the test binary. The bench calls
// neither.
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

fn bench_session_windows(c: &mut Criterion) {
    let mut group = c.benchmark_group("session_windows");
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(50);
    group.warm_up_time(Duration::from_secs(3));
    group.measurement_time(Duration::from_secs(15));

    for (name, count, is_streaming) in [
        ("1_streaming", 1, true),
        ("4_streaming", 4, true),
        ("4_idle", 4, false),
    ] {
        let mut windows = SessionWindows::new(count, 1000);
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

criterion_group!(benches, bench_session_windows);
criterion_main!(benches);
