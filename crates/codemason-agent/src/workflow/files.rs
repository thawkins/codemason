//! Opens, checks and saves one workflow file for an editor.
//!
//! Reading follows the rules of [`super::discovery`]. Writing is stricter,
//! because the files are project content: a repository can prepare links and
//! folders that would send a write somewhere else. [`save_file`] therefore
//! refuses to leave the workflows folder, and it never replaces a text that the
//! person has not seen.
//!
//! Dependencies: [`super::discovery`] (finding and checking),
//! `codemason_types::guard` (containment and the atomic write).

use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use codemason_config::Config;
use codemason_types::guard::{reject_symlink_escape, write_atomic_with};
use codemason_workflow::is_valid_id;

use super::discovery::{
    LoadedWorkflow, Scope, WorkflowError, find_workflow, parse_and_check, project_dir,
};

/// A workflow file that is open, or that is still to be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFile {
    /// File stem, which a valid workflow also uses as its `name`.
    pub name: String,
    /// Full path of the file, directly in its workflows folder.
    pub path: PathBuf,
    /// Whose folder it is in.
    pub scope: Scope,
}

/// What the person last saw on disk, so what [`save_file`] may replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// A file with exactly this text.
    Text(String),
    /// No file.
    Absent,
}

/// What [`save_file`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Saved {
    /// The file now holds the new text.
    Written,
    /// Nothing was written, because the disk does not hold what was expected.
    Changed {
        /// The text there now, or `None` when there is no file. Bytes that are
        /// not valid UTF-8 are shown as U+FFFD.
        on_disk: Option<String>,
    },
}

/// See [`super::WorkflowService::open_file`].
pub(super) fn open(
    name: &str,
    working_dir: &Path,
) -> Result<(WorkflowFile, String), WorkflowError> {
    let (scope, path) = find_workflow(name, working_dir)?;
    let text = std::fs::read_to_string(&path).map_err(|e| cannot_read(&path, e))?;
    let name = name.to_owned();
    Ok((WorkflowFile { name, path, scope }, text))
}

/// See [`super::WorkflowService::new_file`].
pub(super) fn new(name: &str, working_dir: &Path) -> Result<WorkflowFile, WorkflowError> {
    if !is_valid_id(name) {
        return Err(WorkflowError::InvalidName(name.to_owned()));
    }
    let dir = project_dir(working_dir)
        .unwrap_or_else(|| working_dir.join(".codemason").join("workflows"));
    let path = dir.join(format!("{name}.json"));
    // Not `exists`, which does not see a link that leads nowhere.
    match path.symlink_metadata() {
        Ok(_) => return Err(refused(&path, "already exists")),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(cannot_read(&path, e)),
    }
    // Say now what a save would refuse, before there is work to lose. Without
    // a project folder there is no link to look at.
    if dir.ancestors().nth(2).is_some_and(Path::exists) {
        check_project_folder(&path, &dir)?;
    }
    Ok(WorkflowFile {
        name: name.to_owned(),
        path,
        scope: Scope::Project,
    })
}

/// See [`super::WorkflowService::load_file`].
pub(super) fn load(
    file: &WorkflowFile,
    text: &str,
    working_dir: &Path,
    config: &Config,
) -> Result<LoadedWorkflow, WorkflowError> {
    let path = find_same(file, working_dir)?;
    let on_disk = std::fs::read(&path).map_err(|e| cannot_read(&path, e))?;
    if on_disk != text.as_bytes() {
        return Err(refused(&path, "has changed on disk"));
    }
    parse_and_check(&file.name, &path, text.to_owned(), working_dir, config)
}

/// See [`super::WorkflowService::finds_file`]. Gives the path found.
pub(super) fn find_same(file: &WorkflowFile, working_dir: &Path) -> Result<PathBuf, WorkflowError> {
    let path = match find_workflow(&file.name, working_dir) {
        Ok((_, path)) => path,
        Err(WorkflowError::NotFound(_)) => {
            let why = format!("was not found from {}", working_dir.display());
            return Err(refused(&file.path, &why));
        }
        Err(e) => return Err(e),
    };
    if !is_same_path(&path, &file.path) {
        return Err(WorkflowError::Refused(format!(
            "`{}` would run {} instead of {}",
            file.name,
            path.display(),
            file.path.display()
        )));
    }
    Ok(path)
}

/// What `file` holds now.
///
/// # Returns
///
/// Its text, or `None` when there is no file, as in [`Saved::Changed`].
///
/// # Errors
///
/// [`WorkflowError::Refused`] when it is not a regular file, or
/// [`WorkflowError::Io`] when it cannot be read.
pub fn read_file(file: &WorkflowFile) -> Result<Option<String>, WorkflowError> {
    let path = &file.path;
    match path.metadata() {
        // Before any read: reading a pipe would wait for ever.
        Ok(found) if !found.is_file() => return Err(refused(path, "is not a regular file")),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(cannot_read(path, e)),
    }
    let bytes = std::fs::read(path).map_err(|e| cannot_read(path, e))?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Whether both paths lead to one file, however they are spelled.
fn is_same_path(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Save `text` as `file`, but only over what the person has seen.
///
/// An existing file is replaced in one step and keeps its permissions, though
/// not its owner, access lists or hard links. A link stays a link, and the file
/// it leads to is replaced. A new file gets the system's default permissions,
/// and its folder is created when needed.
///
/// The file is compared just before it is replaced. A program that writes to it
/// in the moment between the two loses that change: no lock would stop an
/// editor or git, which know nothing of ours.
///
/// # Arguments
///
/// * `file` - the file, from [`super::WorkflowService::open_file`] or
///   [`super::WorkflowService::new_file`].
/// * `text` - the new text.
/// * `expected` - what the person last saw on disk.
///
/// # Returns
///
/// [`Saved::Changed`], with nothing written, when the disk holds something
/// else. To overwrite that after asking, pass what it reports as `expected`.
///
/// # Errors
///
/// [`WorkflowError::Refused`], with nothing written, when:
///
/// * the file is read-only or not a regular file;
/// * it is a link that leads nowhere or out of its workflows folder, or any
///   link when the project's workflows folder is itself reached through one;
/// * the project's workflows folder leads out of the project;
/// * `expected` is the readable form of a file that is not valid UTF-8, because
///   the person cannot have seen what would be lost;
/// * writing fails.
///
/// [`WorkflowError::Io`] when the file cannot be read.
pub fn save_file(
    file: &WorkflowFile,
    text: &str,
    expected: &Expected,
) -> Result<Saved, WorkflowError> {
    let path = &file.path;
    let dir = path
        .parent()
        .ok_or_else(|| refused(path, "is not in a workflows folder"))?;
    if file.scope == Scope::Project {
        check_project_folder(path, dir)?;
        // Either link alone stays where it belongs, but together they reach
        // any file of the project: `workflows -> ..`, `demo.json -> .git/config`.
        let linked_folder = dir.ancestors().take(2).any(Path::is_symlink);
        if linked_folder && path.is_symlink() {
            let why = "is a link in a workflows folder that is itself reached through a link, \
                       so it is not changed";
            return Err(refused(path, why));
        }
    }
    let expected = match expected {
        Expected::Absent => {
            if create(path, dir, text)? {
                return Ok(Saved::Written);
            }
            None
        }
        Expected::Text(expected) => Some(expected),
    };
    let Some(target) = resolve(path, dir)? else {
        return Ok(Saved::Changed { on_disk: None });
    };
    let bytes = std::fs::read(&target).map_err(|e| cannot_read(&target, e))?;
    let on_disk = String::from_utf8_lossy(&bytes);
    if expected.is_none_or(|expected| *expected != on_disk) {
        let on_disk = Some(on_disk.into_owned());
        return Ok(Saved::Changed { on_disk });
    }
    if on_disk.as_bytes() != bytes {
        let why = "is not valid UTF-8 text, so it is not overwritten";
        return Err(refused(path, why));
    }
    replace(path, &target, text)?;
    Ok(Saved::Written)
}

/// Refuse a project's workflows folder `dir` that a link takes out of the
/// project, or that cannot be created because a link leads nowhere.
fn check_project_folder(path: &Path, dir: &Path) -> Result<(), WorkflowError> {
    // `dir` is `<project>/.codemason/workflows`.
    let (Some(codemason), Some(project)) = (dir.parent(), dir.ancestors().nth(2)) else {
        return Err(refused(path, "is not in a project's workflows folder"));
    };
    reject_symlink_escape(dir, project, "workflows folder")
        .map_err(|why| WorkflowError::Refused(format!("cannot save {}: {why}", path.display())))?;
    for folder in [codemason, dir] {
        if folder.is_symlink() && !folder.exists() {
            return Err(refused(folder, "is a link that leads nowhere"));
        }
    }
    Ok(())
}

/// Create `path` with `text`. False when something is already there.
fn create(path: &Path, dir: &Path, text: &str) -> Result<bool, WorkflowError> {
    std::fs::create_dir_all(dir).map_err(|e| cannot_save(dir, &e))?;
    // `create_new` also fails for a link that leads nowhere, so nothing is
    // written through one.
    let mut file = match std::fs::File::create_new(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(false),
        // Windows denies access instead when a folder has the name.
        Err(_) if path.is_dir() => return Ok(false),
        Err(e) => return Err(cannot_save(path, &e)),
    };
    if let Err(e) = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path); // INTENTIONAL: the write error is the one to report
        return Err(cannot_save(path, &e));
    }
    Ok(true)
}

/// The regular file that `path` leads to, `None` when nothing is there.
fn resolve(path: &Path, dir: &Path) -> Result<Option<PathBuf>, WorkflowError> {
    match path.symlink_metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(cannot_read(path, e)),
    }
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(refused(path, "is a link that leads nowhere"));
        }
        Err(e) => return Err(cannot_read(path, e)),
    };
    let dir = dir.canonicalize().map_err(|e| cannot_read(dir, e))?;
    if !target.starts_with(&dir) {
        let why = format!(
            "is a link to {}, outside its workflows folder, so it is not changed",
            target.display()
        );
        return Err(refused(path, &why));
    }
    // Before any read: reading a pipe would wait for ever.
    if !target.is_file() {
        return Err(refused(path, "is not a regular file"));
    }
    Ok(Some(target))
}

/// Replace the regular file `target`, which `path` leads to.
fn replace(path: &Path, target: &Path, text: &str) -> Result<(), WorkflowError> {
    let permissions = std::fs::metadata(target)
        .map_err(|e| cannot_read(target, e))?
        .permissions();
    // The rename needs no right to write the file itself, so ask for it here:
    // the file can also belong to someone else.
    let writable = std::fs::OpenOptions::new().write(true).open(target);
    if permissions.readonly() || writable.is_err_and(|e| e.kind() == ErrorKind::PermissionDenied) {
        return Err(refused(path, "is read-only, so it is not changed"));
    }
    write_atomic_with(target, |file| {
        file.write_all(text.as_bytes())?;
        // The temporary file is owner-only until here.
        file.set_permissions(permissions)
    })
    .map_err(|e| cannot_save(path, &e))
}

/// A refusal that says what about `path` is in the way.
fn refused(path: &Path, why: &str) -> WorkflowError {
    WorkflowError::Refused(format!("{} {why}", path.display()))
}

/// A write that failed, with the reason the system gave.
fn cannot_save(path: &Path, e: &std::io::Error) -> WorkflowError {
    WorkflowError::Refused(format!("cannot save {}: {e}", path.display()))
}

fn cannot_read(path: &Path, source: std::io::Error) -> WorkflowError {
    WorkflowError::Io {
        path: path.to_path_buf(),
        source,
    }
}
