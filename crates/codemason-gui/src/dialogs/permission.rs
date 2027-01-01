//! The labels of a permission request, shared by its transcript card.
//!
//! A permission request is no longer a dialog: it is drawn as a card in the transcript
//! of the session that asked (`panels::permission_card`). This module keeps the words
//! the card and its tests use, so the wording of the three answers lives in one place.
//!
//! Dependencies: none beyond std.

/// Title of a permission request, shown on the card and as its accessible label.
pub const PERMISSION_TITLE: &str = "Permission required";

/// The button that allows this request (`y`).
pub const ALLOW: &str = "Allow";

/// The button that allows this permission from now on (`a`).
pub const ALLOW_ALWAYS: &str = "Allow always";

/// The button that denies the request (`n`).
pub const DENY: &str = "Deny";

/// The heading over an edit's diffs.
pub const CHANGES_LABEL: &str = "Changes:";

/// The heading over a shell call's command.
pub const COMMAND_LABEL: &str = "Command:";

/// The keyboard hint under the actions.
pub const HINT: &str = "Press y to allow, a to allow always, n to deny";
