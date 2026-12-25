//! Several transcripts in windows of one context: what one session's change
//! costs the windows of the others.

#[path = "support/mod.rs"]
mod support;

use support::session_windows::SessionWindows;

/// What a view has done so far: messages rendered, offsets rebuilt and
/// messages laid out in its last frame.
fn counts(windows: &SessionWindows, index: usize) -> (usize, usize, usize) {
    let view = windows.view(index);
    (
        view.render_count(),
        view.offset_rebuild_count(),
        view.layout_count(),
    )
}

/// Every window draws its transcript and shows its end, as the bench assumes.
fn assert_all_show_their_end(windows: &SessionWindows) {
    for index in 0..4 {
        assert!(
            windows.view(index).layout_count() > 0,
            "window {index} draws no message"
        );
        assert!(
            windows.shows_end(index),
            "window {index} does not show the end of its transcript"
        );
    }
}

#[test]
fn a_streaming_session_lays_out_only_itself() {
    let mut windows = SessionWindows::new(4, 60);
    assert_all_show_their_end(&windows);
    let before: Vec<_> = (0..4).map(|i| counts(&windows, i)).collect();

    windows.stream(0);
    windows.frame();

    assert_all_show_their_end(&windows);
    assert_eq!(
        windows.view(0).render_count(),
        before[0].0 + 1,
        "the streaming reply is rendered again"
    );
    for (index, before) in before.iter().enumerate().skip(1) {
        assert_eq!(
            counts(&windows, index),
            *before,
            "window {index} did work for another session's change"
        );
    }
}
