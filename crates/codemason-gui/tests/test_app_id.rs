//! The window's application id, and the desktop entry it has to name.
//!
//! A dock, a taskbar and the desktop's window list match a window to a
//! `.desktop` file by the window's application id: the id has to equal the
//! entry's file name (`<id>.desktop`) and its `StartupWMClass`. A window whose
//! id names no entry is under no launcher at all, which is how it ends up
//! reachable only with Alt+Tab.
//!
//! The window's id cannot be read back without a display, so the check is on
//! the two things that must agree: the viewport the window is opened with,
//! and the desktop entry shipped for it.

use codemason_gui::main_thread::{APP_ID, window_viewport};

/// The desktop entry shipped in `scripts/`, which the shipped entry is built
/// from.
fn desktop_entry() -> &'static str {
    include_str!("../../../scripts/cdmn.desktop")
}

/// The value of `key` in `entry`, or `None` when the entry does not set it.
fn entry_value<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    entry.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim())
    })
}

#[test]
fn test_app_id_is_on_the_viewport_the_window_opens_with() {
    let viewport = window_viewport();
    assert_eq!(
        viewport.app_id.as_deref(),
        Some(APP_ID),
        "the window's application id is what eframe copies onto the created window"
    );
}

#[test]
fn test_app_id_is_a_desktop_file_name_and_no_title() {
    assert!(
        !APP_ID.is_empty()
            && APP_ID
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.'),
        "an application id is a desktop file name: {APP_ID:?}"
    );
    assert!(
        !APP_ID.contains('/') && !APP_ID.contains(' '),
        "an application id is a desktop file stem, not a path or a title: {APP_ID:?}"
    );
}

#[test]
fn test_desktop_entry_startup_wm_class_matches_the_app_id() {
    assert_eq!(
        entry_value(desktop_entry(), "StartupWMClass"),
        Some(APP_ID),
        "GNOME's dash matches an X11 window to its launcher by WM_CLASS, so the \
         entry's StartupWMClass is the window's application id"
    );
}

#[test]
fn test_desktop_entry_file_name_matches_the_app_id() {
    // The entry ships as `scripts/cdmn.desktop`, so the id the window is
    // opened with has to be that file's stem: under Wayland that stem is the
    // only thing matching a window to its launcher.
    assert_eq!(
        APP_ID, "cdmn",
        "the shipped entry is scripts/{APP_ID}.desktop; renaming the id means \
         renaming the entry with it"
    );
}
