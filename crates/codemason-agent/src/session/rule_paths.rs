//! Where a path of a tool call leads, for the permission rules.
//!
//! A rule names files, but a model can write the path of one file in many ways.
//! [`places`] resolves a path before the rules see it. Depends on the file system:
//! it follows symlinks.

use std::path::{Component, Path, PathBuf};

use codemason_config::dir_lists::is_builtin_denied;
use codemason_config::permission::Spelling;

use super::loop_state::lexical_normalize;

/// How many links that lead to nothing are followed for one path.
const MAX_DANGLING_LINKS: u8 = 16;

/// One place that a resource stands for.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
    /// The ways to write it, the one to show and store first.
    pub spellings: Vec<Spelling>,
    /// The working folder as an absolute path, if the place is inside it.
    root: Option<String>,
}

impl Place {
    /// The place of a resource that is not a path, such as the text of a search.
    #[must_use]
    pub fn of_text(text: &str) -> Self {
        Self {
            spellings: vec![Spelling::new(text)],
            root: None,
        }
    }

    /// Whether `denylist`, with the built-in patterns in it, covers this place. If a
    /// built-in pattern covers the whole working folder, its absolute path does not
    /// count: who opens a folder in `/etc` wants to work there.
    #[must_use]
    pub fn is_denied(&self, denylist: &globset::GlobSet) -> bool {
        let root = self.root.as_deref();
        let in_system = root.filter(|root| is_builtin_denied(&format!("{root}/")));
        self.spellings
            .iter()
            .filter(|spelling| !in_system.is_some_and(|root| spelling.text().starts_with(root)))
            .any(|spelling| spelling.is_in(denylist))
    }

    /// Whether `allowlist` covers this place.
    #[must_use]
    pub fn is_allowed(&self, allowlist: &globset::GlobSet) -> bool {
        self.spellings
            .iter()
            .any(|spelling| spelling.is_in(allowlist))
    }
}

/// The places that `path` stands for, seen from `working_dir`: the one it names,
/// and the one where the system ends up, if a symlink leads elsewhere.
///
/// A place in `working_dir` is written relative to it, with `/`, and one outside as
/// an absolute path. A pattern can also start with `./`, `../` or the root. A folder
/// can have a `/` at the end, so that `secrets/**` matches `secrets`.
#[must_use]
pub fn places(working_dir: &Path, path: &str) -> Vec<Place> {
    let working_dir = std::path::absolute(working_dir).unwrap_or_else(|_| working_dir.into());
    let full = working_dir.join(path);
    let roots = [
        plain(&lexical_normalize(&working_dir)),
        plain(&real_place(&working_dir)),
    ];
    let is_folder = path.ends_with('/') || full.is_dir();
    let mut places: Vec<_> = [lexical_normalize(&full), real_place(&full)]
        .iter()
        .map(|place| describe(&plain(place), &roots, is_folder))
        .collect();
    places.dedup();
    places
}

/// The place at the absolute path `place`, see [`places`].
fn describe(place: &Path, roots: &[PathBuf; 2], is_folder: bool) -> Place {
    let absolute = place.to_string_lossy().into_owned();
    let inside = roots
        .iter()
        .find_map(|root| Some((root, place.strip_prefix(root).ok()?)));
    let mut spellings = if let Some((_, relative)) = inside {
        let relative = with_slashes(relative);
        let relative = if relative.is_empty() {
            ".".to_string()
        } else {
            relative
        };
        let from_root = absolute
            .split_once(['/', '\\'])
            .map_or("", |(_, rest)| rest)
            .to_string();
        vec![
            Spelling::new(&relative),
            Spelling::only_from_start(format!("./{relative}"), format!("_/{relative}")),
            Spelling::only_from_start(absolute, from_root),
        ]
    } else {
        let mut all = vec![Spelling::new(absolute)];
        all.extend(roots.iter().filter_map(|root| upwards(root, place)));
        all
    };
    if is_folder {
        let folders: Vec<_> = spellings
            .iter()
            .filter(|spelling| spelling.text() != "." && !spelling.text().ends_with('/'))
            .map(Spelling::as_folder)
            .collect();
        spellings.extend(folders);
    }
    Place {
        spellings,
        root: inside.map(|(root, _)| root.to_string_lossy().into_owned()),
    }
}

/// `place` as a path that goes up from `root` with `../`; `None` if they have
/// nothing in common, as two drives of Windows.
fn upwards(root: &Path, place: &Path) -> Option<Spelling> {
    let common: PathBuf = root
        .components()
        .zip(place.components())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a)
        .collect();
    if common.as_os_str().is_empty() {
        return None;
    }
    let ups = root.strip_prefix(&common).ok()?.components().count();
    let rest = with_slashes(place.strip_prefix(&common).ok()?);
    let text = format!("{}{rest}", "../".repeat(ups));
    let decoy = format!("_{}", text.strip_prefix("..")?);
    Some(Spelling::only_from_start(text, decoy))
}

/// A relative path, `/`-separated on every system.
fn with_slashes(path: &Path) -> String {
    let names: Vec<_> = path
        .components()
        .map(|name| name.as_os_str().to_string_lossy())
        .collect();
    names.join("/")
}

/// Where the system ends up when it opens or creates the absolute `path`. It
/// follows a link before it goes up with `..`, and creates the target of a link
/// that leads to nothing.
fn real_place(path: &Path) -> PathBuf {
    let mut links = MAX_DANGLING_LINKS;
    follow(path, &mut links)
}

/// [`real_place`], which may follow `links` more links that lead to nothing. All
/// parts of the path share them, or a link to itself would multiply the work.
fn follow(path: &Path, links: &mut u8) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let mut place = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                place.pop();
            }
            Component::Prefix(_) | Component::RootDir => place.push(component),
            Component::Normal(name) => {
                let folder = place.clone();
                place.push(name);
                if let Ok(real) = place.canonicalize() {
                    place = real;
                } else if *links > 0
                    && let Ok(target) = place.read_link()
                {
                    *links -= 1;
                    place = follow(&folder.join(target), links);
                }
            }
        }
    }
    place
}

/// `path` without the `\\?\` that Windows puts in front of a resolved path; a
/// rule is written without it.
fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}
