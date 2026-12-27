//! Native file dialogs for the window, built on craft-dialogs.
//!
//! The GUI asks for a path in the places the terminal frontend has the user
//! type one (the ribbon's File and Insert tabs, [`crate::ribbon`], and the
//! prompt's `+` menu, [`crate::panels::prompt`]):
//!
//! | [`FileIntent`] | Dialog | Typed TUI path it stands for |
//! |---|---|---|
//! | [`FileIntent::Attach`] | Open, several images | an image path staged for the next message (`Alt+V` with a path on the clipboard) |
//! | [`FileIntent::AttachFiles`] | Open, several files of any kind | the prompt `+` menu's **add files or pictures**: an image staged as an attachment, anything else named as an `@` reference |
//! | [`FileIntent::AttachFolder`] | Folder | the prompt `+` menu's **add folder**: the folder named as an `@` reference |
//! | [`FileIntent::OpenProject`] | Folder | `/project add <path>` |
//! | [`FileIntent::NewProjectDir`] | Folder | `/session new <path>` (`App::new_session_in_dir`, its path branch), the directory `/new` then scaffolds into |
//! | [`FileIntent::AddRoot`] | Folder | `/dirs add roots <path> --global` (`App::add_allowed_root`) |
//!
//! A chosen path goes to the same app-core action the typed
//! path reaches (`App::attach_image_path`, `App::attach_file_path`,
//! `App::attach_folder_path`, `App::new_session_in_dir`, `App::add_project`,
//! `App::add_allowed_root`), so the two frontends cannot drift. No folder is
//! ever parsed as command text: a name with spaces, quotes or a leading `--`
//! is the folder it names. The **Open** and **New** entries open a folder that
//! the launch directory or a configured root already permits at once; only a
//! folder outside every permitted root asks first
//! ([`crate::dialogs::trust_folder`]), and is opened once the user trusts it
//! and the trust dialog has added it to the permitted roots.
//! A cancelled dialog changes nothing; one that could not be shown is logged
//! as a warning.
//!
//! [`FileDialogs`] never blocks the event loop: [`FileDialogs::ask`] queues
//! a request, [`FileDialogs::show_pending`] shows it at the end of a frame
//! with the window as parent, and the answer is taken on a later frame
//! ([`FileDialogs::take_answers`]). The dialog wakes the window when it
//! answers, through the context bound with [`FileDialogs::bind`].
//!
//! A [`FileRequest`] names the session that asked, because another one can be
//! selected before the dialog answers. The shell hands the answer to that one.
//!
//! Files that are dropped on a window ([`take_dropped`]) are attached as
//! the `+` menu attaches them.
//!
//! Dependencies: `craft-dialogs` (queued native dialogs over `rfd`),
//! `egui` (the repaint wake), `eframe` (the parent
//! window), `codemason-app-core` (the
//! actions the answers run) and `tracing`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use codemason_app_core::app::{App, LogLevel, OriginPlace, SessionOrigin};
use craft_dialogs::{Answer, Dialogs, FileDialog, Override};

use crate::dialogs;

/// The extensions the attach dialog offers: the ones app-core accepts as
/// images (`is_image_path`).
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif", "svg",
];

/// What a file dialog's answer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileIntent {
    /// Stage the chosen images as attachments for the next message.
    Attach,
    /// Attach any chosen files to the next message: an image becomes an image
    /// attachment, anything else is mentioned as an `@` reference
    /// (`App::attach_file_path`). This is the prompt `+` menu's **add files or
    /// pictures** entry.
    AttachFiles,
    /// Attach the chosen folder to the next message as an `@` reference
    /// (`App::attach_folder_path`). This is the prompt `+` menu's **add
    /// folder** entry.
    AttachFolder,
    /// Register the chosen folder as a project (`/project add`).
    OpenProject,
    /// Start a session in the chosen folder (`/session new`), where `/new`
    /// scaffolds the new project.
    NewProjectDir,
    /// Add the chosen folder to the permitted roots (`/dirs add roots
    /// <path> --global`), from the `Config > Setup > Dirs` dialog.
    AddRoot,
}

impl FileIntent {
    /// The native dialog this intent shows.
    ///
    /// # Arguments
    ///
    /// * `start` - the folder the dialog opens in, when there is one.
    ///
    /// # Returns
    ///
    /// The craft-dialogs request: several images for [`Self::Attach`], any
    /// number of any kind of file for [`Self::AttachFiles`], one folder for
    /// the rest.
    #[must_use]
    pub fn dialog(self, start: Option<&Path>) -> FileDialog {
        let dialog = match self {
            Self::Attach => FileDialog::open_many()
                .title("Attach images")
                .filter("Images", IMAGE_EXTENSIONS),
            Self::AttachFiles => FileDialog::open_many().title("Add files or pictures"),
            Self::AttachFolder => FileDialog::folder().title("Add folder"),
            Self::OpenProject => FileDialog::folder().title("Open project"),
            Self::NewProjectDir => {
                FileDialog::folder().title("Choose the folder for the new project")
            }
            Self::AddRoot => FileDialog::folder().title("Add a root directory"),
        };
        match start {
            Some(dir) => dialog.directory(dir),
            None => dialog,
        }
    }
}

/// A file dialog that a person has asked for.
#[derive(Clone, Debug)]
pub struct FileRequest {
    /// What the chosen path is for.
    pub intent: FileIntent,
    /// The session of the window where they asked.
    pub asker: SessionOrigin,
    /// The folder of that session, in which the dialog opens.
    start: Option<PathBuf>,
}

impl FileRequest {
    /// The dialog of `intent` for the current session of `app`.
    ///
    /// # Arguments
    ///
    /// * `app` - the App, with the session of the window that asks as the current one.
    /// * `intent` - what the chosen path is for.
    #[must_use]
    pub fn new(app: &App, intent: FileIntent) -> Self {
        let start = &app.cwd_path;
        Self {
            intent,
            asker: app.session_origin(),
            start: (!start.as_os_str().is_empty()).then(|| start.clone()),
        }
    }
}

/// The egui memory slot of the dialogs a panel asked for this frame.
fn requested_id() -> egui::Id {
    egui::Id::unique("codemason_file_dialog_requests")
}

/// Ask the window to show a file dialog of `intent` for the current session.
///
/// A panel draws without owning the window's [`FileDialogs`], so it cannot
/// queue one itself: it records the request here and the shell opens it after
/// drawing ([`take_requested`]), exactly as the ribbon's own items do. The
/// prompt's `+` menu asks this way, so its two entries run the same dialogs and
/// the same app-core actions as the ribbon's **Insert > Images**.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App, with the session of the window being drawn.
/// * `intent` - what the chosen path is for.
pub fn request(ctx: &egui::Context, app: &App, intent: FileIntent) {
    let request = FileRequest::new(app, intent);
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<FileRequest>>(requested_id())
            .push(request);
    });
    // The work of the main window opens it, whichever window has asked.
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// Take the dialogs the panels asked for this frame, in order.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The requests in the order they were made; the queue is left empty.
pub fn take_requested(ctx: &egui::Context) -> Vec<FileRequest> {
    ctx.data_mut(|d| d.remove_temp::<Vec<FileRequest>>(requested_id()))
        .unwrap_or_default()
}

/// The window's file dialogs: the queued requests, the one on screen and
/// the answers not yet taken, plus the context their answers wake.
pub struct FileDialogs {
    /// The requests that were not shown yet.
    waiting: VecDeque<FileRequest>,
    dialogs: Dialogs<FileRequest>,
    ctx: Arc<OnceLock<egui::Context>>,
}

impl std::fmt::Debug for FileDialogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDialogs")
            .field("open", &self.dialogs.is_open())
            .field("queued", &self.waiting.len())
            .finish_non_exhaustive()
    }
}

impl Default for FileDialogs {
    fn default() -> Self {
        Self::new()
    }
}

impl FileDialogs {
    /// Create the dialogs, not yet bound to a window.
    ///
    /// # Returns
    ///
    /// Dialogs whose answers wake the context given to [`Self::bind`]
    /// (its main window); before that, nothing is woken.
    #[must_use]
    pub fn new() -> Self {
        let ctx: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
        let wake_ctx = Arc::clone(&ctx);
        let dialogs = Dialogs::new(Arc::new(move || {
            if let Some(ctx) = wake_ctx.get() {
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }));
        Self {
            waiting: VecDeque::new(),
            dialogs,
            ctx,
        }
    }

    /// Wake `ctx` when a dialog answers. Only the first context is kept.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    pub fn bind(&self, ctx: &egui::Context) {
        // A second call keeps the context already bound (one window).
        let _ = self.ctx.set(ctx.clone()); // INTENTIONAL: already bound to this window
    }

    /// Queue the dialog of `request`; it shows at the next
    /// [`Self::show_pending`] once earlier ones have answered.
    ///
    /// # Arguments
    ///
    /// * `request` - what the chosen path is for, and which session asks.
    pub fn ask(&mut self, request: FileRequest) {
        // Asking again brings the open panel to the front, on macOS. Elsewhere the
        // dialogs are modal, and this does nothing.
        self.dialogs.raise();
        self.waiting.push_back(request);
    }

    /// Show the next queued dialog unless one is open. Called at the end of
    /// every frame on the main thread, with the window as `parent`.
    ///
    /// # Arguments
    ///
    /// * `parent` - the window the dialog belongs to, or `None` (a harness
    ///   with no native window).
    pub fn show_pending(&mut self, parent: Option<&eframe::Frame>) {
        if self.dialogs.is_open() {
            return;
        }
        if let Some(request) = self.waiting.pop_front() {
            let dialog = request.intent.dialog(request.start.as_deref());
            self.dialogs.ask(dialog, request);
            self.dialogs.show_pending(parent);
        }
    }

    /// Show the next queued dialog if the window of a session asks for it. It does
    /// not wait for a frame of the main window, which the desktop does not draw
    /// while it is minimized, and does not belong to it either. eframe does not say
    /// which native window is that of the session, so the dialog has no parent.
    ///
    /// # Arguments
    ///
    /// * `app` - the App, which knows where the session is.
    pub fn show_pending_of_windows(&mut self, app: &App) {
        let next = self.waiting.front();
        let is_of_window = next
            .is_some_and(|next| matches!(app.place_of_origin(&next.asker), OriginPlace::Window(_)));
        if is_of_window {
            self.show_pending(None);
        }
    }

    /// The answers that came in since the last call, in the order asked.
    ///
    /// # Returns
    ///
    /// Each answer with the request it is for.
    pub fn take_answers(&mut self) -> Vec<(FileRequest, Answer)> {
        self.dialogs.take_answers()
    }

    /// Whether a dialog is on screen or its answer is not yet taken.
    ///
    /// # Returns
    ///
    /// `true` while a dialog is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.dialogs.is_open()
    }

    /// Answer every request with `answer_with` instead of a native dialog
    /// (for tests and scripted runs); `None` shows native dialogs again.
    ///
    /// # Arguments
    ///
    /// * `answer_with` - the stand-in for the user's choice.
    pub fn set_override(&mut self, answer_with: Option<Override>) {
        self.dialogs.set_override(answer_with);
    }
}

/// The paths that were chosen in a dialog.
///
/// # Arguments
///
/// * `app` - the App, whose log says that no dialog could be shown.
/// * `answer` - how the dialog ended.
///
/// # Returns
///
/// `None` when nothing was chosen: a cancelled dialog changes nothing.
pub fn chosen_paths(app: &mut App, answer: Answer) -> Option<Vec<PathBuf>> {
    match answer {
        Answer::Paths(paths) => (!paths.is_empty()).then_some(paths),
        // A file dialog never answers with a message-box button.
        Answer::Cancelled | Answer::Message(_) => None,
        Answer::Unavailable(why) => {
            app.push_log(
                LogLevel::Warn,
                format!("[files] the file dialog could not be shown: {why}"),
                None,
            );
            None
        }
    }
}

/// Attach the chosen `paths` to the next message of the current session.
///
/// - [`FileIntent::Attach`] stages each image with `App::attach_image_path`.
/// - [`FileIntent::AttachFiles`] stages each file with `App::attach_file_path`.
/// - [`FileIntent::AttachFolder`] mentions the folder with
///   `App::attach_folder_path`.
///
/// The other intents attach nothing.
///
/// # Arguments
///
/// * `app` - the App, with the session that asked as the current one.
/// * `intent` - what the paths were chosen for.
/// * `paths` - the chosen paths.
pub fn attach(app: &mut App, intent: FileIntent, paths: &[PathBuf]) {
    for path in paths {
        match intent {
            FileIntent::Attach => {
                app.attach_image_path(path);
            }
            // One entry point for both kinds: an image is staged as an image
            // part, anything else is mentioned as an `@` reference, so the model
            // is given the file either way.
            FileIntent::AttachFiles => {
                app.attach_file_path(path);
            }
            FileIntent::AttachFolder => {
                app.attach_folder_path(path);
            }
            FileIntent::OpenProject | FileIntent::NewProjectDir | FileIntent::AddRoot => {}
        }
    }
}

/// Take the files that were dropped on the window being drawn, to be attached to the
/// next message of its session as the prompt's `+` menu does: a folder by its name, any
/// other file as [`FileIntent::AttachFiles`].
///
/// The whole window takes them, as the desktop does not say where they were dropped.
/// A drop has no effect under a dialog, nor in the main window while the prompt of the
/// selected session is in another one. A compaction and the external editor do not
/// matter: the `+` menu works then too. Nor does it matter which pane has the keyboard,
/// as a drop is no key.
///
/// # Arguments
///
/// * `ctx` - the frame's context, in the pass of that window.
/// * `app` - the App, with the session of that window as the current one.
///
/// # Returns
///
/// Each path with what it is for.
pub fn take_dropped(ctx: &egui::Context, app: &App) -> Vec<(FileIntent, PathBuf)> {
    let dropped = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
    if dropped.is_empty()
        || dialogs::covers_prompt(app)
        || dialogs::replaces_tab_menu(ctx, app)
        || crate::dock_tabs::open_menu(ctx).is_some()
        || dialogs::blocks_other_windows(ctx, app)
        || dialogs::workflow_editor::is_in_front(app)
        || crate::panels::prompt::is_in_own_window(ctx, app)
    {
        return Vec::new();
    }
    let paths = dropped.iter().map(|file| file.path().to_path_buf());
    let with_intent = paths.map(|path| {
        let intent = if path.is_dir() {
            FileIntent::AttachFolder
        } else {
            FileIntent::AttachFiles
        };
        (intent, path)
    });
    with_intent.collect()
}

/// Add the chosen folder to the permitted roots, as `/dirs add roots <path> --global`
/// does: it is saved in the user-global config and available at once. The open Dirs
/// dialog shows it, or why it was refused.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose roots change.
/// * `folder` - the chosen folder.
pub fn add_root(ctx: &egui::Context, app: &mut App, folder: &Path) {
    let root = folder.display().to_string();
    match app.add_allowed_root(&root) {
        Ok(()) => {
            app.status = "dirs: add".to_string();
            dialogs::dirs::refresh(ctx, app);
        }
        Err(message) => {
            app.push_log(
                LogLevel::Warn,
                format!("[dirs] could not add `{root}`: {message}"),
                None,
            );
            app.status = format!("dirs: {message}");
            dialogs::dirs::set_error(ctx, message);
        }
    }
}

/// Run the File-tab action a trusted folder was chosen for.
///
/// Called for a folder that is permitted, or once the trust-folder confirmation has
/// saved it as a permitted root. The path is taken as a [`Path`], never as command text,
/// so a name with spaces, quotes or a leading `--` is the folder it names.
///
/// # Arguments
///
/// * `app` - the application the action acts on.
/// * `intent` - what the folder was chosen for.
/// * `folder` - the trusted folder.
pub fn run_trusted(app: &mut App, intent: FileIntent, folder: &Path) {
    match intent {
        FileIntent::OpenProject => app.add_project(folder),
        FileIntent::NewProjectDir => app.new_session_in_dir(folder),
        FileIntent::Attach
        | FileIntent::AttachFiles
        | FileIntent::AttachFolder
        | FileIntent::AddRoot => {}
    }
}
