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
//! [`apply_answer`] hands a chosen path to the same app-core action the typed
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
//! Dependencies: `craft-dialogs` (queued native dialogs over `rfd`),
//! `egui` (the repaint wake), `eframe` (the parent
//! window), `codemason-app-core` (the
//! actions the answers run) and `tracing`.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use codemason_app_core::app::{App, LogLevel};
use craft_dialogs::{Answer, Dialogs, FileDialog, Override};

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

/// The egui memory slot of the dialogs a panel asked for this frame.
fn requested_id() -> egui::Id {
    egui::Id::unique("codemason_file_dialog_requests")
}

/// Ask the window to show a file dialog of `intent`.
///
/// A panel draws without owning the window's [`FileDialogs`], so it cannot
/// queue one itself: it records the intent here and the shell opens it after
/// drawing ([`take_requested`]), exactly as the ribbon's own items do. The
/// prompt's `+` menu asks this way, so its two entries run the same dialogs and
/// the same app-core actions as the ribbon's **Insert > Images**.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `intent` - what the chosen path is for.
pub fn request(ctx: &egui::Context, intent: FileIntent) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<FileIntent>>(requested_id())
            .push(intent);
    });
    ctx.request_repaint();
}

/// Take the dialogs the panels asked for this frame, in order.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// The intents in the order they were asked for; the queue is left empty.
pub fn take_requested(ctx: &egui::Context) -> Vec<FileIntent> {
    ctx.data_mut(|d| d.remove_temp::<Vec<FileIntent>>(requested_id()))
        .unwrap_or_default()
}

/// The window's file dialogs: the queued requests, the one on screen and
/// the answers not yet taken, plus the context their answers wake.
pub struct FileDialogs {
    dialogs: Dialogs<FileIntent>,
    ctx: Arc<OnceLock<egui::Context>>,
}

impl std::fmt::Debug for FileDialogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDialogs")
            .field("open", &self.dialogs.is_open())
            .field("queued", &self.dialogs.queued())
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
        Self { dialogs, ctx }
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

    /// Queue the dialog of `intent`; it shows at the next
    /// [`Self::show_pending`] once earlier ones have answered.
    ///
    /// # Arguments
    ///
    /// * `intent` - what the chosen path is for.
    /// * `start` - the folder the dialog opens in, when there is one.
    pub fn ask(&mut self, intent: FileIntent, start: Option<&Path>) {
        self.dialogs.ask(intent.dialog(start), intent);
    }

    /// Show the next queued dialog unless one is open. Called at the end of
    /// every frame on the main thread, with the window as `parent`.
    ///
    /// # Arguments
    ///
    /// * `parent` - the window the dialog belongs to, or `None` (a harness
    ///   with no native window).
    pub fn show_pending(&mut self, parent: Option<&eframe::Frame>) {
        self.dialogs.show_pending(parent);
    }

    /// The answers that came in since the last call, in the order asked.
    ///
    /// # Returns
    ///
    /// Each answer with the intent it was asked for.
    pub fn take_answers(&mut self) -> Vec<(FileIntent, Answer)> {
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

/// Run what a dialog's answer asks for.
///
/// - [`Answer::Paths`]: [`FileIntent::Attach`] stages each image with
///   `App::attach_image_path`; [`FileIntent::AttachFiles`] stages each file
///   with `App::attach_file_path`; [`FileIntent::AttachFolder`] mentions the
///   folder with `App::attach_folder_path`; [`FileIntent::AddRoot`] adds the
///   folder to the permitted roots with `App::add_allowed_root` and refreshes
///   the open Dirs dialog;
///   [`FileIntent::OpenProject`] and [`FileIntent::NewProjectDir`] run the
///   action at once when [`App::session_path_permitted`] says the launch
///   directory or a configured root already permits the folder, and otherwise
///   open the trust-folder confirmation, which adds the root and then runs the
///   action ([`run_trusted`]) only once the user trusts the folder.
/// - [`Answer::Cancelled`]: nothing changes.
/// - [`Answer::Unavailable`]: no dialog could be shown; logged as a warning.
///
/// # Arguments
///
/// * `ctx` - the frame's context, for the trust-folder confirmation and the
///   Dirs dialog refresh.
/// * `app` - the application the answer acts on.
/// * `intent` - what the dialog was asked for.
/// * `answer` - how it ended.
pub async fn apply_answer(ctx: &egui::Context, app: &mut App, intent: FileIntent, answer: Answer) {
    let paths = match answer {
        Answer::Paths(paths) => paths,
        // A file dialog never answers with a message-box button.
        Answer::Cancelled | Answer::Message(_) => return,
        Answer::Unavailable(why) => {
            app.push_log(
                LogLevel::Warn,
                format!("[files] the file dialog could not be shown: {why}"),
                None,
            );
            return;
        }
    };
    let Some(first) = paths.first() else {
        return;
    };
    match intent {
        FileIntent::Attach => {
            for path in &paths {
                app.attach_image_path(path);
            }
        }
        FileIntent::AttachFiles => {
            // One entry point for both kinds: an image is staged as an image
            // part, anything else is mentioned as an `@` reference, so the model
            // is given the file either way.
            for path in &paths {
                app.attach_file_path(path);
            }
        }
        FileIntent::AttachFolder => {
            app.attach_folder_path(first);
        }
        FileIntent::AddRoot => {
            // The same effect as `/dirs add roots <path> --global`: saved into
            // the user-global config and available at once.
            let root = first.display().to_string();
            match app.add_allowed_root(&root) {
                Ok(()) => {
                    app.status = "dirs: add".to_string();
                    crate::dialogs::dirs::refresh(ctx, app);
                }
                Err(message) => {
                    app.push_log(
                        LogLevel::Warn,
                        format!("[dirs] could not add `{root}`: {message}"),
                        None,
                    );
                    app.status = format!("dirs: {message}");
                    crate::dialogs::dirs::set_error(ctx, message);
                }
            }
        }
        FileIntent::OpenProject | FileIntent::NewProjectDir => {
            // A folder the launch directory or a configured root already permits
            // needs no trust: run it at once. Only a folder outside every
            // permitted root is asked about, so trusting it adds a root that is
            // not already covered.
            if app.session_path_permitted(first) {
                run_trusted(app, intent, first);
            } else {
                crate::dialogs::trust_folder::open(ctx, first, intent);
            }
        }
    }
}

/// Run the File-tab action a trusted folder was chosen for.
///
/// Called by the window once the trust-folder confirmation has saved the folder
/// as a permitted root. The path is taken as a [`Path`], never as command text,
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
