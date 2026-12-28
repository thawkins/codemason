//! Editing the prompt in an external editor (`/editor`, leader `e`).
//!
//! [`edit_prompt_file`] writes the prompt to a file in a scratch directory, runs
//! the user's editor on it and returns what was saved, with the file.
//! [`edit_in_external_editor`] returns the text alone. The app does not call it: it
//! stays because the tests of the editor use it.
//! [`editor_from_env`] picks the editor: `$VISUAL`, then `$EDITOR`. The
//! editor text is run by the shell (`sh -c` on Unix, `cmd /C` on Windows) so
//! it may carry arguments, e.g. `code --wait`.
//!
//! The App side ([`App::begin_external_edit`] /
//! [`App::finish_external_edit_of_file`]) locks the prompt of the session that
//! asked while the editor runs, and puts the result back there; the frontend
//! runs the editor off its UI thread.
//!
//! Depends on `tempfile` and `std::process`.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::app::{App, LogLevel, OriginPlace};

/// What the status line says when a second prompt is to be edited. There is one
/// external editor for all sessions.
pub const EDITOR_ALREADY_OPEN: &str = "[warn] the external editor is already open";

/// The editor to run: `$VISUAL`, then `$EDITOR`; `None` when neither is set
/// to a non-blank value.
#[must_use]
pub fn editor_from_env() -> Option<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())
}

/// What was written in the external editor, and the file it is in. The file is
/// removed with this value.
#[derive(Debug)]
pub struct EditedPrompt {
    /// The file's contents, without one trailing newline (editors add one).
    text: String,
    file: tempfile::TempPath,
}

/// Edit `text` in `editor` and return the saved contents.
///
/// # Arguments
///
/// * `text` - the starting contents.
/// * `editor` - the editor command, possibly with arguments; the file path is
///   appended as its last argument.
/// * `scratch_dir` - where the temporary file is created (and removed).
///
/// # Returns
///
/// The file's contents after the editor exits, without one trailing newline
/// (editors add one).
///
/// # Errors
///
/// As [`edit_prompt_file`].
pub fn edit_in_external_editor(text: &str, editor: &str, scratch_dir: &Path) -> Result<String> {
    edit_prompt_file(text, editor, scratch_dir).map(|edited| edited.text)
}

/// [`edit_in_external_editor`] that leaves the file to the caller, for
/// [`App::finish_external_edit_of_file`].
///
/// # Arguments
///
/// As [`edit_in_external_editor`].
///
/// # Returns
///
/// What was saved, with its file.
///
/// # Errors
///
/// When the file cannot be written or read back, the editor cannot start, or
/// it exits unsuccessfully.
pub fn edit_prompt_file(text: &str, editor: &str, scratch_dir: &Path) -> Result<EditedPrompt> {
    std::fs::create_dir_all(scratch_dir)
        .with_context(|| format!("cannot create {}", scratch_dir.display()))?;
    let file = tempfile::Builder::new()
        .prefix("codemason-prompt-")
        .suffix(".md")
        .tempfile_in(scratch_dir)
        .context("cannot create the prompt file")?;
    std::fs::write(file.path(), text).context("cannot write the prompt file")?;
    let status = editor_command(editor, file.path())
        .status()
        .with_context(|| format!("cannot run editor '{editor}'"))?;
    if !status.success() {
        bail!("editor '{editor}' exited with {status}");
    }
    let mut text = std::fs::read_to_string(file.path()).context("cannot read the edited prompt")?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    let file = file.into_temp_path();
    Ok(EditedPrompt { text, file })
}

/// The shell command that runs `editor` on `path`. The path is passed as a
/// positional argument, never spliced into the command text.
#[cfg(unix)]
fn editor_command(editor: &str, path: &Path) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(path);
    command
}

/// The shell command that runs `editor` on `path`.
#[cfg(windows)]
fn editor_command(editor: &str, path: &Path) -> Command {
    let mut command = Command::new("cmd");
    command
        .arg("/C")
        .arg(format!("{editor} \"{}\"", path.display()));
    command
}

impl App {
    /// Start editing the prompt of the current session externally: lock it and
    /// return its text for the editor.
    ///
    /// # Returns
    ///
    /// The prompt text, or `None` when an external edit is already running, of
    /// this session or another one.
    pub fn begin_external_edit(&mut self) -> Option<String> {
        if self.external_editor_open {
            return None;
        }
        self.external_editor_open = true;
        self.external_editor_owner = Some(self.session_origin());
        self.status = "[wait] editor: waiting for the external editor".to_string();
        Some(self.session.input.clone())
    }

    /// [`Self::finish_external_edit`] with the file of the prompt. When the session
    /// was closed meanwhile, the file stays and the log says where it is.
    ///
    /// # Arguments
    ///
    /// * `result` - what [`edit_prompt_file`] returned.
    pub fn finish_external_edit_of_file(&mut self, result: Result<EditedPrompt>) {
        let result = result.map(|EditedPrompt { text, file }| {
            let owner = self.external_editor_owner.as_ref();
            let is_closed = owner.is_none_or(|it| self.place_of_origin(it) == OriginPlace::Closed);
            if is_closed {
                self.keep_prompt_file(file);
            }
            text
        });
        self.finish_external_edit(result);
    }

    /// Keep the prompt file of a closed session, and log its path.
    fn keep_prompt_file(&mut self, file: tempfile::TempPath) {
        let line = match file.keep() {
            Ok(path) => format!(
                "[editor] the session was closed; its edited prompt is in {}",
                path.display()
            ),
            Err(err) => format!("[editor] the session was closed; its prompt file is lost: {err}"),
        };
        self.push_log_no_agent(LogLevel::Warn, line);
    }

    /// End an external edit: unlock the prompt and, on success, replace the
    /// prompt of the session the edit started in with the edited text
    /// (cursor at the end), wherever that session is shown, or if it is not.
    /// When it was closed meanwhile, no prompt is replaced: the text is
    /// reported to the closed session. On failure, keep the prompt and report
    /// the error in the status line of its window.
    ///
    /// # Arguments
    ///
    /// * `result` - what [`edit_in_external_editor`] returned.
    pub fn finish_external_edit(&mut self, result: Result<String>) {
        self.external_editor_open = false;
        // A warning does not go away by itself.
        self.end_wait_lines(EDITOR_ALREADY_OPEN);
        let Some(owner) = self.external_editor_owner.take() else {
            return;
        };
        let status = match result {
            Ok(text) => {
                let is_taken = self.with_origin(&owner, |app| {
                    app.session.input.clone_from(&text);
                    app.set_cursor_char_index_clamped(usize::MAX);
                    app.refresh_input_menus();
                });
                if is_taken.is_some() {
                    "editor: prompt updated".to_string()
                } else {
                    self.report_edited_prompt(owner.id(), &text)
                }
            }
            Err(e) => crate::status_text::editor_failed(format!("{e:#}")),
        };
        // It can have got its id, or a window, meanwhile.
        let place = self.place_of_origin(&owner);
        let window = match &place {
            OriginPlace::Window(id) => Some(id.as_str()),
            OriginPlace::Main | OriginPlace::Parked | OriginPlace::Closed => None,
        };
        self.show_job_status(window, "editor", |app| app.status = status);
    }

    /// Report the edited prompt to its session `owner`, which was closed.
    ///
    /// # Returns
    ///
    /// The status line that says where it is.
    fn report_edited_prompt(&mut self, owner: Option<&str>, text: &str) -> String {
        let kept = self.report_to_origin(
            owner,
            &format!(
                "From: /editor\n\nThis session was closed while its prompt was \
                 in the external editor. The edited prompt:\n\n{text}"
            ),
        );
        let place = if kept {
            "shown when it is opened again"
        } else {
            "in the log"
        };
        format!("[warn] editor: the session was closed; the text is {place}")
    }
}
