//! The keys and buttons that `cdmn-desk` presses for an action, as the desktop names them.
//!
//! Keys are X keysyms, which the RemoteDesktop portal takes: a Latin-1 character is its
//! code point, any other character is `0x0100_0000` plus its code point. Only the keys in
//! `codemason_types::desk::KEYS` have a name here.
//!
//! Dependencies: none.

/// The evdev code of the left mouse button.
pub const BUTTON_LEFT: i32 = 0x110;

/// The keysym that types `c`.
///
/// # Arguments
/// * `c` - the character to type.
///
/// # Returns
/// The keysym, as the portal takes it.
#[must_use]
pub fn keysym_of_char(c: char) -> i32 {
    let code = u32::from(c);
    // Both forms are below 0x0110_FFFF, which fits an i32.
    let keysym = if code < 0x100 {
        code
    } else {
        0x0100_0000 | code
    };
    i32::try_from(keysym).unwrap_or(0)
}

/// The keysym of a key of `codemason_types::desk::KEYS`.
///
/// # Arguments
/// * `name` - the key's name, such as `Return`.
///
/// # Returns
/// The keysym, or `None` for a name that has none here.
#[must_use]
pub fn keysym_of_key(name: &str) -> Option<i32> {
    Some(match name {
        "Return" => 0xff0d,
        "Escape" => 0xff1b,
        "Tab" => 0xff09,
        "BackSpace" => 0xff08,
        "Delete" => 0xffff,
        "Up" => 0xff52,
        "Down" => 0xff54,
        "Left" => 0xff51,
        "Right" => 0xff53,
        "Home" => 0xff50,
        "End" => 0xff57,
        "Page_Up" => 0xff55,
        "Page_Down" => 0xff56,
        _ => return None,
    })
}
