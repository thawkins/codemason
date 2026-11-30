//! New session dialog, opened from the sidebar's project menu, the heading
//! shortcuts (`n` and `b`) and the ribbon's `New session`.
//!
//! One text field, the name the new session gets, and `Enter` starts it in
//! the project the dialog was opened on; `Esc` cancels. When the dialog was
//! opened for `New session on branch` it also gives the session its own git
//! worktree, on a branch picked (`branch`) when the dialog opened, so a fresh
//! random branch is proposed and never one that already exists.
//!
//! The dialog replaces the `/session new ...` line the menu and the ribbon
//! used to type into the prompt: that line landed in the prompt of whichever
//! session was focused - or waited in the input queue behind a running turn -
//! rather than starting a session (UI-01). Here the answer is passed to
//! [`App::open_new_session_in_project`] as values, so nothing is parsed from
//! command text and nothing is queued.

use std::collections::HashSet;
use std::path::Path;

use crate::app::App;
use crate::branch_names;
use crate::input_event::{Key, KeyInput};
use crate::input_field::InputField;

/// The open `New session` dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSessionDialog {
    /// The project the session is created in.
    pub project_id: String,
    /// Its name, for the title.
    pub project_name: String,
    /// The branch the session gets its own worktree at; `None` starts it in
    /// the project's own worktree.
    pub branch: Option<String>,
    /// The name typed for the session; blank leaves it untitled, and it is
    /// then named from its first prompt as before.
    pub name: InputField,
    /// Why the last attempt failed, shown inside the dialog.
    pub error: Option<String>,
}

impl NewSessionDialog {
    /// The dialog's title (and accessible name), naming the project and, for
    /// a session with its own worktree, the branch.
    #[must_use]
    pub fn title(&self) -> String {
        match &self.branch {
            Some(branch) => format!("New session on branch {branch}: {}", self.project_name),
            None => format!("New session: {}", self.project_name),
        }
    }

    /// The name to give the session: the field's text, trimmed, or `None`
    /// when it is blank.
    #[must_use]
    pub fn session_name(&self) -> Option<String> {
        let name = self.name.text().trim();
        (!name.is_empty()).then(|| name.to_string())
    }
}

/// Opens the dialog for project `project_id`, with a fresh random name in its
/// field; with `on_branch` the session also gets its own worktree on a random
/// branch that does not exist yet.
///
/// # Errors
///
/// Returns a message when the project does not exist.
pub fn open(app: &mut App, project_id: &str, on_branch: bool) -> Result<(), String> {
    let project = app
        .project_manager()
        .get(project_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "that project is no longer listed".to_string())?;
    let branch = on_branch.then(|| {
        let taken = branch_names_in(&project.worktree);
        branch_names::unused_branch_name(|name| taken.contains(name))
    });
    // A session with its own worktree is named after its branch; the name
    // starts as a readable random one either way.
    let name = branch
        .clone()
        .unwrap_or_else(branch_names::random_branch_name);
    app.sidebar.new_session = Some(NewSessionDialog {
        project_id: project.id,
        project_name: project.name,
        branch,
        name: InputField::with_text(name),
        error: None,
    });
    // The dialog has the keyboard now, so the sidebar gives it up: typing
    // names the session rather than moving the sidebar's cursor.
    app.sidebar.focused = false;
    Ok(())
}

/// Starts the session the dialog describes and closes it, or keeps it open
/// with the reason it could not start.
fn confirm(app: &mut App) {
    let Some(dialog) = app.sidebar.new_session.clone() else {
        return;
    };
    let project = match app.project_manager().get(&dialog.project_id) {
        Ok(Some(project)) => project,
        Ok(None) => {
            fail(app, "that project is no longer listed".to_string());
            return;
        }
        Err(e) => {
            fail(app, e.to_string());
            return;
        }
    };
    let name = dialog.session_name();
    match app.open_new_session_in_project(&project, dialog.branch.as_deref(), name.as_deref()) {
        Ok(()) => {
            app.sidebar.new_session = None;
            app.sidebar.focused = false;
            app.sidebar.dirty = true;
        }
        Err(message) => fail(app, message),
    }
}

/// Shows `message` in the dialog, which stays open.
fn fail(app: &mut App, message: String) {
    if let Some(dialog) = app.sidebar.new_session.as_mut() {
        dialog.error = Some(message);
    }
}

/// Handles a key while the dialog is open.
///
/// # Returns
///
/// `true` when the dialog is open (it consumes every key), `false` otherwise.
pub fn handle_key(app: &mut App, key: KeyInput) -> bool {
    let Some(dialog) = app.sidebar.new_session.as_mut() else {
        return false;
    };
    match key.key {
        Key::Esc => app.sidebar.new_session = None,
        Key::Enter => confirm(app),
        _ => {
            dialog.name.handle_key(key);
            dialog.error = None;
        }
    }
    true
}

/// Puts pasted `text` in the name field.
///
/// # Returns
///
/// `true` when the dialog is open (the paste is its own), `false` otherwise.
pub fn handle_paste(app: &mut App, text: &str) -> bool {
    let Some(dialog) = app.sidebar.new_session.as_mut() else {
        return false;
    };
    for c in text.chars().filter(|c| !c.is_control()) {
        dialog.name.insert_char(c);
    }
    dialog.error = None;
    true
}

/// Names of the local and remote-tracking branches of the repository at
/// `repo` (`main`, and `feature` for `origin/feature`); empty when git
/// cannot list them.
fn branch_names_in(repo: &Path) -> HashSet<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
        ])
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                line.strip_prefix("refs/heads/").or_else(|| {
                    line.strip_prefix("refs/remotes/")
                        .and_then(|rest| rest.split_once('/'))
                        .map(|(_, branch)| branch)
                })
            })
            .map(str::to_string)
            .collect(),
        Ok(out) => {
            tracing::debug!(status = %out.status, "branches not listed");
            HashSet::new()
        }
        Err(e) => {
            tracing::debug!(error = %e, "branches not listed");
            HashSet::new()
        }
    }
}
