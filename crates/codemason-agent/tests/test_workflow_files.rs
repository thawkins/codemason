//! Opening, checking and saving one workflow file: which file is meant, what
//! may be replaced, and what a save reports instead of losing text.
//!
//! Every test points `XDG_CONFIG_HOME` at a scratch folder and holds the
//! binary-wide env lock. Every project has its own `.codemason/workflows`,
//! because the upward search would otherwise reach the checkout's own.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use codemason_agent::Config;
use codemason_agent::event::EventBus;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::tool::create_default_registry;
use codemason_agent::workflow::{
    Expected, Saved, Scope, WorkflowError, WorkflowFile, WorkflowService, check, load_workflow,
    read_file, save_file,
};
use codemason_workflow::{Severity, Workflow};

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

/// Points `XDG_CONFIG_HOME` somewhere for one test, restoring it on drop.
struct XdgGuard(Option<std::ffi::OsString>);

impl XdgGuard {
    // env-isolation: `World` holds the binary-wide lock around this guard.
    fn set(path: &Path) -> Self {
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: process-global mutation; the caller holds the binary-wide env lock.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", path) };
        Self(previous)
    }
}

impl Drop for XdgGuard {
    fn drop(&mut self) {
        // SAFETY: restores the value saved in set.
        unsafe {
            match &self.0 {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
    }
}

/// A project with an empty workflows folder, an empty user config folder and
/// a service for the project. The lock is released last.
struct World {
    service: WorkflowService,
    project: tempfile::TempDir,
    xdg: tempfile::TempDir,
    _env: XdgGuard,
    _lock: MutexGuard<'static, ()>,
}

impl World {
    fn new() -> Self {
        Self::with_config(Config::default())
    }

    fn with_config(config: Config) -> Self {
        let lock = crate::global_env_lock();
        let project = crate::test_temp_dir().expect("project dir");
        let xdg = crate::test_temp_dir().expect("xdg dir");
        let env = XdgGuard::set(xdg.path());
        std::fs::create_dir_all(project.path().join(".codemason/workflows")).expect("folder");
        Self {
            service: service(project.path(), config),
            project,
            xdg,
            _env: env,
            _lock: lock,
        }
    }

    /// The project's workflows folder, spelled as the service spells it:
    /// `absolute` takes the `..` out of the scratch folder's path on Windows.
    fn dir(&self) -> PathBuf {
        let project = std::path::absolute(self.project.path()).expect("absolute");
        project.join(".codemason").join("workflows")
    }

    /// The user's workflows folder.
    fn user_dir(&self) -> PathBuf {
        self.xdg.path().join("codemason").join("workflows")
    }
}

fn service(dir: &Path, config: Config) -> WorkflowService {
    let event_bus = Arc::new(EventBus::new(16));
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let processor = processor_fixture::processor(
        Arc::new(SessionManager::new(storage, Arc::clone(&event_bus))),
        Arc::new(ProviderRegistry::new()),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(Vec::new()))),
        event_bus,
        Some(config),
    );
    WorkflowService::new(Arc::new(processor), dir.to_path_buf())
}

/// A workflow with one agent step run by `agent`.
fn workflow_json(name: &str, agent: &str) -> String {
    format!(
        r#"{{"version":1,"name":"{name}","roles":{{"builder":{{"agent":"{agent}"}}}},
        "steps":{{"build":{{"type":"agent","role":"builder","prompt":"go"}}}}}}"#
    )
}

fn write(dir: &Path, file: &str, text: impl AsRef<[u8]>) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create dir");
    let path = dir.join(file);
    std::fs::write(&path, text).expect("write file");
    path
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read file")
}

/// The project file `path`.
fn project_file(path: &Path) -> WorkflowFile {
    WorkflowFile {
        name: path.file_stem().unwrap().to_str().unwrap().to_string(),
        path: path.to_path_buf(),
        scope: Scope::Project,
    }
}

fn text(expected: &str) -> Expected {
    Expected::Text(expected.to_string())
}

/// The names in `dir`, so that a left-over temporary file is noticed.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Asserts a refusal whose message names `path` and says `why`.
#[track_caller]
fn assert_refused<T: std::fmt::Debug>(result: Result<T, WorkflowError>, path: &Path, why: &str) {
    let err = result.expect_err("must be refused");
    assert!(matches!(err, WorkflowError::Refused(_)), "got {err:?}");
    let message = err.to_string();
    assert!(
        message.contains(&path.display().to_string()) && message.contains(why),
        "got {message}"
    );
}

#[track_caller]
fn assert_changed(saved: Saved, expected: Option<&str>) {
    let Saved::Changed { on_disk } = saved else {
        panic!("expected Changed, got {saved:?}");
    };
    assert_eq!(on_disk.as_deref(), expected);
}

#[test]
fn open_finds_the_same_file_as_run() {
    let w = World::new();
    let user = write(&w.user_dir(), "demo.json", workflow_json("demo", "general"));
    let (file, source) = w.service.open_file("demo").expect("opens");
    assert_eq!((file.path, file.scope), (user, Scope::User));
    assert_eq!(source, w.service.load("demo").expect("loads").source);

    // The project's file wins, with its text exactly as it is on disk.
    let exact = format!("\u{feff}{}\r\n", workflow_json("demo", "general"));
    let path = write(&w.dir(), "demo.json", &exact);
    let (file, source) = w.service.open_file("demo").expect("opens");
    assert_eq!(file, project_file(&path));
    assert_eq!(source, exact);
    assert_eq!(source, w.service.load("demo").expect("loads").source);

    let err = w.service.open_file("nope").unwrap_err();
    assert!(matches!(err, WorkflowError::NotFound(_)), "got {err:?}");
    let err = w.service.open_file("../demo").unwrap_err();
    assert!(matches!(err, WorkflowError::InvalidName(_)), "got {err:?}");
}

#[test]
fn open_returns_text_that_does_not_parse() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "{ not json");
    let (file, source) = w.service.open_file("demo").expect("opens");
    assert_eq!(file, project_file(&path));
    assert_eq!(source, "{ not json");
}

#[test]
fn new_refuses_a_used_name_and_writes_nothing() {
    let w = World::new();
    let used = write(&w.dir(), "used.json", "{ not json");
    assert_refused(w.service.new_file("used"), &used, "already exists");
    let folder = w.dir().join("folder.json");
    std::fs::create_dir(&folder).expect("folder");
    assert_refused(w.service.new_file("folder"), &folder, "already exists");
    let err = w.service.new_file("Not Valid").unwrap_err();
    assert!(matches!(err, WorkflowError::InvalidName(_)), "got {err:?}");

    // A user file of that name is no obstacle.
    write(&w.user_dir(), "fresh.json", "{}");
    let file = w.service.new_file("fresh").expect("free name");
    assert_eq!(file, project_file(&w.dir().join("fresh.json")));

    // From a subfolder, the project's folder is still the one meant.
    let sub = w.project.path().join("a").join("b");
    std::fs::create_dir_all(&sub).expect("subfolder");
    let from_sub = service(&sub, Config::default());
    assert_eq!(from_sub.new_file("fresh").expect("free name"), file);

    assert_eq!(names(&w.dir()), ["folder.json", "used.json"]);
    assert_eq!(names(&sub), Vec::<String>::new());
}

#[test]
fn new_uses_the_service_folder_when_no_project_has_one() {
    let _w = World::new();
    // A folder that does not exist, right below the root, so that the upward
    // search finds nothing and nothing could be written by accident.
    let dir = std::path::absolute("/codemason-test-no-such-folder").expect("path");
    let file = service(&dir, Config::default()).new_file("demo");
    let path = dir.join(".codemason").join("workflows").join("demo.json");
    assert_eq!(file.expect("free name"), project_file(&path));
    assert!(!dir.exists());
}

#[cfg(unix)]
#[test]
fn new_refuses_a_name_held_by_a_dangling_link() {
    let w = World::new();
    let path = w.dir().join("demo.json");
    std::os::unix::fs::symlink("nowhere.json", &path).expect("link");
    assert_refused(w.service.new_file("demo"), &path, "already exists");
}

#[test]
fn save_creates_the_folder() {
    let w = World::new();
    // Built by hand: `new_file` would find the checkout's folder from here.
    let path = w.project.path().join("sub/.codemason/workflows/demo.json");
    std::fs::create_dir(w.project.path().join("sub")).expect("sub");
    let file = project_file(&path);
    let saved = save_file(&file, "text", &Expected::Absent).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&path), "text");
    assert_eq!(names(path.parent().unwrap()), ["demo.json"]);
}

#[test]
fn create_never_replaces_a_file() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "theirs");
    let saved = save_file(&project_file(&path), "mine", &Expected::Absent).expect("answers");
    assert_changed(saved, Some("theirs"));
    assert_eq!(read(&path), "theirs");

    let folder = w.dir().join("folder.json");
    std::fs::create_dir(&folder).expect("folder");
    let result = save_file(&project_file(&folder), "mine", &Expected::Absent);
    assert_refused(result, &folder, "not a regular file");
}

#[test]
fn save_reports_a_changed_file() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "old");
    let file = project_file(&path);
    let saved = save_file(&file, "mine", &text("old")).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&path), "mine");

    std::fs::write(&path, "theirs").expect("other program");
    let saved = save_file(&file, "mine 2", &text("mine")).expect("answers");
    assert_changed(saved, Some("theirs"));
    assert_eq!(read(&path), "theirs");
    assert_eq!(names(&w.dir()), ["demo.json"]);
}

#[test]
fn save_reports_a_deleted_file() {
    let w = World::new();
    let file = project_file(&w.dir().join("demo.json"));
    let saved = save_file(&file, "mine", &text("old")).expect("answers");
    assert_changed(saved, None);
    assert_eq!(names(&w.dir()), Vec::<String>::new());

    // The folder may be gone as well, and is not made again unasked.
    std::fs::remove_dir(w.dir()).expect("remove folder");
    let saved = save_file(&file, "mine", &text("old")).expect("answers");
    assert_changed(saved, None);
    assert!(!w.dir().exists());

    let saved = save_file(&file, "mine", &Expected::Absent).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&file.path), "mine");
}

#[test]
fn overwrite_replaces_only_the_version_that_was_shown() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "second");
    let file = project_file(&path);
    let shown = save_file(&file, "mine", &text("first")).expect("answers");
    assert_changed(shown, Some("second"));

    // It changes again while the difference is on screen.
    std::fs::write(&path, "third").expect("other program");
    let shown = save_file(&file, "mine", &text("second")).expect("answers");
    assert_changed(shown, Some("third"));
    assert_eq!(read(&path), "third");

    let saved = save_file(&file, "mine", &text("third")).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&path), "mine");
}

#[test]
fn text_that_is_not_utf8_is_shown_but_never_overwritten() {
    let w = World::new();
    let bytes = b"caf\xe9";
    let path = write(&w.dir(), "demo.json", bytes);
    let file = project_file(&path);
    for expected in [text("old"), Expected::Absent] {
        let saved = save_file(&file, "mine", &expected).expect("answers");
        assert_changed(saved, Some("caf\u{fffd}"));
    }
    // What was shown is not what the file holds, so it cannot be confirmed.
    let result = save_file(&file, "mine", &text("caf\u{fffd}"));
    assert_refused(result, &path, "not valid UTF-8");
    assert_eq!(std::fs::read(&path).expect("read"), bytes);
}

#[cfg(unix)]
#[test]
fn save_keeps_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "0");
    let file = project_file(&path);
    for (i, mode) in [0o644, 0o755].into_iter().enumerate() {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        let saved = save_file(&file, &(i + 1).to_string(), &text(&i.to_string()));
        assert_eq!(saved.expect("saves"), Saved::Written);
        let now = std::fs::metadata(&path).expect("stat").permissions().mode();
        assert_eq!(now & 0o7777, mode, "{:o} became {:o}", mode, now & 0o7777);
    }
}

#[cfg(unix)]
#[test]
fn new_file_has_default_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let w = World::new();
    let mode = |path: &Path| std::fs::metadata(path).expect("stat").permissions().mode();
    // What the system gives any new file here, whatever the umask is.
    let plain = write(w.project.path(), "plain", "x");
    let file = w.service.new_file("demo").expect("free name");
    let saved = save_file(&file, "text", &Expected::Absent).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(mode(&file.path), mode(&plain));
}

#[test]
fn read_only_file_is_refused() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "old");
    let before = std::fs::metadata(&path).expect("stat").permissions();
    let mut read_only = before.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&path, read_only).expect("chmod");

    let result = save_file(&project_file(&path), "mine", &text("old"));
    std::fs::set_permissions(&path, before).expect("chmod back");
    assert_refused(result, &path, "read-only");
    assert_eq!(read(&path), "old");
}

#[cfg(unix)]
#[test]
fn link_inside_the_folder_stays_a_link() {
    let w = World::new();
    let target = write(&w.dir(), "real.json", "old");
    let link = w.dir().join("demo.json");
    std::os::unix::fs::symlink("real.json", &link).expect("link");

    let saved = save_file(&project_file(&link), "mine", &text("old")).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("real.json"));
    assert!(target.symlink_metadata().unwrap().is_file());
    assert_eq!(read(&target), "mine");
}

#[cfg(unix)]
#[test]
fn link_out_of_the_folder_is_refused() {
    let w = World::new();
    // Inside the project, but not in the workflows folder.
    let target = write(w.project.path(), "package.json", "old");
    let link = w.dir().join("demo.json");
    std::os::unix::fs::symlink(&target, &link).expect("link");

    for expected in [text("old"), text("other"), Expected::Absent] {
        let result = save_file(&project_file(&link), "mine", &expected);
        assert_refused(result, &link, "outside");
    }
    assert_eq!(read(&target), "old");

    // The same rule holds in the user's folder.
    std::fs::create_dir_all(w.user_dir()).expect("folder");
    let link = w.user_dir().join("demo.json");
    std::os::unix::fs::symlink(&target, &link).expect("link");
    let file = WorkflowFile {
        scope: Scope::User,
        ..project_file(&link)
    };
    assert_refused(save_file(&file, "mine", &text("old")), &link, "outside");
    assert_eq!(read(&target), "old");
}

#[cfg(unix)]
#[test]
fn dangling_link_is_not_written_through() {
    let w = World::new();
    let link = w.dir().join("demo.json");
    std::os::unix::fs::symlink("nowhere.json", &link).expect("link");
    for expected in [text("old"), Expected::Absent] {
        let result = save_file(&project_file(&link), "mine", &expected);
        assert_refused(result, &link, "leads nowhere");
    }
    assert_eq!(names(&w.dir()), ["demo.json"]);
}

#[cfg(unix)]
#[test]
fn linked_workflows_folder_out_of_the_project_is_refused() {
    let w = World::new();
    let outside = crate::test_temp_dir().expect("outside");
    let target = write(&outside.path().join("workflows"), "demo.json", "old");

    // Either folder of the path can be the link.
    std::fs::remove_dir(w.dir()).expect("remove");
    std::os::unix::fs::symlink(target.parent().unwrap(), w.dir()).expect("link");
    let used = project_file(&w.dir().join("demo.json"));
    let free = project_file(&w.dir().join("free.json"));
    let check = |dir: &Path| {
        assert_refused(save_file(&used, "mine", &text("old")), dir, "outside");
        assert_refused(save_file(&free, "mine", &Expected::Absent), dir, "outside");
    };
    check(&w.dir());

    let codemason = w.project.path().join(".codemason");
    std::fs::remove_dir_all(&codemason).expect("remove");
    std::os::unix::fs::symlink(outside.path(), &codemason).expect("link");
    check(&w.dir());

    assert_eq!(read(&target), "old");
    assert_eq!(names(target.parent().unwrap()), ["demo.json"]);

    // Nor is a missing folder made at the far end of a link.
    std::fs::remove_file(&codemason).expect("remove link");
    let missing = outside.path().join("missing");
    std::os::unix::fs::symlink(&missing, &codemason).expect("link");
    let result = save_file(&free, "mine", &Expected::Absent);
    assert_refused(result, &codemason, "leads nowhere");
    assert!(!missing.exists());
}

#[cfg(unix)]
#[test]
fn linked_workflows_folder_inside_the_project_is_used() {
    let w = World::new();
    let shared = w.project.path().join("shared");
    let target = write(&shared, "demo.json", "old");
    std::fs::remove_dir(w.dir()).expect("remove");
    std::os::unix::fs::symlink(&shared, w.dir()).expect("link");
    let file = project_file(&w.dir().join("demo.json"));
    let saved = save_file(&file, "mine", &text("old")).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&target), "mine");
}

#[cfg(unix)]
#[test]
fn file_link_in_a_linked_workflows_folder_is_refused() {
    let w = World::new();
    let config = write(&w.project.path().join(".git"), "config", "old");
    let codemason = w.project.path().join(".codemason");
    let link = w.dir().join("demo.json");
    let refuse = || {
        assert_eq!(read(&link), "old", "the links lead to the file");
        for expected in [text("old"), Expected::Absent] {
            let result = save_file(&project_file(&link), "mine", &expected);
            assert_refused(result, &link, "itself reached through a link");
        }
        assert_eq!(read(&config), "old");
    };

    // Each link alone stays in the project, together they reach any file.
    std::fs::remove_dir(w.dir()).expect("remove");
    std::os::unix::fs::symlink("..", w.dir()).expect("link folder");
    let demo = w.project.path().join("demo.json");
    std::os::unix::fs::symlink(".git/config", &demo).expect("link file");
    refuse();

    // The same with the folder above as the link.
    std::fs::remove_dir_all(&codemason).expect("remove");
    let shared = w.project.path().join("shared");
    std::fs::create_dir(&shared).expect("folder");
    std::os::unix::fs::symlink("..", shared.join("workflows")).expect("link folder");
    std::os::unix::fs::symlink("shared", &codemason).expect("link folder");
    refuse();
    std::fs::remove_file(shared.join("workflows")).expect("remove link");
    std::fs::create_dir(shared.join("workflows")).expect("folder");
    let real = write(&shared.join("workflows"), "real.json", "old");
    std::os::unix::fs::symlink("real.json", &link).expect("link file");
    refuse();
    assert_eq!(read(&real), "old");
}

#[cfg(unix)]
#[test]
fn linked_user_folder_may_hold_file_links() {
    let w = World::new();
    let dotfiles = w.xdg.path().join("dotfiles");
    let target = write(&dotfiles, "real.json", "old");
    std::os::unix::fs::symlink("real.json", dotfiles.join("demo.json")).expect("link file");
    std::fs::create_dir_all(w.user_dir().parent().unwrap()).expect("folder");
    std::os::unix::fs::symlink(&dotfiles, w.user_dir()).expect("link folder");

    let (file, opened) = w.service.open_file("demo").expect("opens");
    assert_eq!(file.scope, Scope::User);
    let saved = save_file(&file, "mine", &Expected::Text(opened)).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(read(&target), "mine");
}

#[cfg(unix)]
#[test]
fn new_refuses_a_folder_that_save_would_refuse() {
    let w = World::new();
    let outside = crate::test_temp_dir().expect("outside");
    std::fs::remove_dir(w.dir()).expect("remove");
    let path = w.dir().join("demo.json");
    std::os::unix::fs::symlink(outside.path(), w.dir()).expect("link");
    let new = w.service.new_file("demo").expect_err("refused").to_string();
    let save = save_file(&project_file(&path), "mine", &Expected::Absent);
    assert!(new.contains("outside"), "got {new}");
    assert_eq!(new, save.expect_err("refused").to_string());
    assert_eq!(names(outside.path()), Vec::<String>::new());
}

#[test]
fn open_and_save_keeps_every_byte() {
    let w = World::new();
    let json = workflow_json("demo", "general").replace('\n', "\r\n");
    let bytes = format!("\u{feff}{json}\r\n").into_bytes();
    assert!(bytes.starts_with(b"\xef\xbb\xbf{") && json.contains("\r\n"));
    let path = write(&w.dir(), "demo.json", &bytes);
    let (file, opened) = w.service.open_file("demo").expect("opens");
    let saved = save_file(&file, &opened, &text(&opened)).expect("saves");
    assert_eq!(saved, Saved::Written);
    assert_eq!(std::fs::read(&path).expect("read"), bytes);
}

#[cfg(unix)]
#[test]
fn load_file_accepts_another_spelling_of_the_path() {
    let w = World::new();
    let source = workflow_json("demo", "general");
    write(&w.dir(), "demo.json", &source);
    let (file, _) = w.service.open_file("demo").expect("opens");
    let alias = w.xdg.path().join("alias");
    std::os::unix::fs::symlink(w.project.path(), &alias).expect("link");
    let through_alias = service(&alias, Config::default());
    let loaded = through_alias.load_file(&file, &source).expect("same file");
    assert_eq!(loaded.source, source);
}

#[test]
fn load_file_refuses_other_text_and_a_shadowed_file() {
    let w = World::new();
    let source = workflow_json("demo", "general");
    let user = write(&w.user_dir(), "demo.json", &source);
    let (file, opened) = w.service.open_file("demo").expect("opens");
    let loaded = w.service.load_file(&file, &opened).expect("loads");
    assert_eq!(loaded.source, source);
    assert_eq!(loaded.workflow.name, "demo");

    let other = format!("{source}\n");
    assert_refused(w.service.load_file(&file, &other), &user, "changed");

    // A project file of the same name now runs instead, even with equal text.
    let project = write(&w.dir(), "demo.json", &source);
    assert_refused(w.service.load_file(&file, &source), &project, "instead of");

    std::fs::remove_file(&project).expect("remove");
    std::fs::remove_file(&user).expect("remove");
    assert_refused(w.service.load_file(&file, &source), &user, "not found");
}

#[test]
fn finds_file_ignores_the_text_but_not_the_path() {
    let w = World::new();
    let user = write(&w.user_dir(), "demo.json", "{ broken");
    let (file, _) = w.service.open_file("demo").expect("opens");
    w.service.finds_file(&file).expect("this same file");

    let project = write(&w.dir(), "demo.json", "{ broken");
    assert_refused(w.service.finds_file(&file), &project, "instead of");

    std::fs::remove_file(&project).expect("remove");
    std::fs::remove_file(&user).expect("remove");
    assert_refused(w.service.finds_file(&file), &user, "not found");
}

#[test]
fn read_file_gives_what_is_there_now() {
    let w = World::new();
    let path = write(&w.dir(), "demo.json", "one");
    let (file, _) = w.service.open_file("demo").expect("opens");
    std::fs::write(&path, b"two \xff").expect("write");
    let text = read_file(&file).expect("reads");
    assert_eq!(text.as_deref(), Some("two \u{fffd}"));

    std::fs::remove_file(&path).expect("remove");
    assert_eq!(read_file(&file).expect("reads"), None);

    std::fs::create_dir(&path).expect("folder");
    assert_refused(read_file(&file), &path, "not a regular file");
}

#[test]
fn load_file_reports_what_is_wrong_with_the_workflow() {
    let w = World::new();
    let source = workflow_json("demo", "no-such-agent");
    write(&w.dir(), "demo.json", &source);
    let (file, _) = w.service.open_file("demo").expect("opens");
    let err = w.service.load_file(&file, &source).unwrap_err();
    assert!(matches!(err, WorkflowError::Invalid(_)), "got {err:?}");
}

#[test]
fn check_reports_what_load_reports() {
    let w = World::new();
    let config = Config::default();
    let source =
        workflow_json("other", "no-such-agent").replace(r#""prompt":"go""#, r#""prompt":"""#);
    write(&w.dir(), "demo.json", &source);
    let workflow = Workflow::parse(&source).expect("parses");
    let issues = check(&workflow, "demo", |name| name == "general");
    let (errors, warnings): (Vec<_>, Vec<_>) = issues
        .into_iter()
        .partition(|i| i.severity == Severity::Error);
    let messages: Vec<&str> = errors.iter().map(|i| i.message.as_str()).collect();
    assert!(
        messages.iter().any(|m| m.contains("demo.json")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("no-such-agent")),
        "{messages:?}"
    );
    let err = load_workflow("demo", w.project.path(), &config).unwrap_err();
    let WorkflowError::Invalid(loaded) = err else {
        panic!("expected Invalid, got {err}");
    };
    assert_eq!(loaded, errors);
    assert!(!warnings.is_empty(), "the empty prompt is a warning");

    // With the errors gone, the same warnings come with the loaded workflow.
    let source = source
        .replace("other", "demo")
        .replace("no-such-agent", "general");
    write(&w.dir(), "demo.json", &source);
    let loaded = load_workflow("demo", w.project.path(), &config).expect("loads");
    assert_eq!(loaded.warnings, warnings);
}

#[test]
fn agent_names_are_those_that_exist() {
    let mut config = Config::default();
    config.agent.insert("configured".into(), Default::default());
    let w = World::with_config(config.clone());
    let agents = w.project.path().join(".codemason").join("agents");
    let profile = |name: &str| format!("---\nname: {name}\ndescription: Test\n---\nDo it.\n");
    write(&agents, "mine.md", profile("mine"));
    write(&agents, "general.md", profile("general"));

    let names = w.service.agent_names();
    for name in ["general", "configured", "mine", "custom:general"] {
        assert_eq!(
            names.iter().filter(|n| *n == name).count(),
            1,
            "{name}: {names:?}"
        );
    }
    assert!(names.is_sorted(), "{names:?}");
    for name in &names {
        assert!(
            codemason_agent::agent::agent_exists(name, &config, w.project.path()),
            "{name}"
        );
    }
}

#[test]
fn is_agent_name_agrees_with_agent_exists() {
    let mut config = Config::default();
    config.agent.insert("configured".into(), Default::default());
    let w = World::with_config(config.clone());
    let agents = w.project.path().join(".codemason").join("agents");
    let profile = |name: &str| format!("---\nname: {name}\ndescription: Test\n---\nDo it.\n");
    write(&agents, "mine.md", profile("mine"));
    write(&agents, "general.md", profile("general"));

    let names = w.service.agent_names();
    for (name, known) in [
        ("general", true),
        ("configured", true),
        ("mine", true),
        ("custom:mine", true),
        // Built-in, with and without a custom agent of the same name.
        ("custom:general", true),
        ("custom:explore", false),
        ("unknown", false),
        ("custom:unknown", false),
        ("custom:custom:general", false),
    ] {
        let exists = codemason_agent::agent::agent_exists(name, &config, w.project.path());
        assert_eq!(exists, known, "agent_exists: {name}");
        assert_eq!(
            WorkflowService::is_agent_name(&names, name),
            known,
            "{name}"
        );
    }
}
