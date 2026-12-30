//! Where a path of a tool call leads, for the permission rules.
//!
//! A rule names files, but a model can write the path of one file in many ways.
//! [`places`] resolves a path before the rules see it. Depends on the file system:
//! it follows symlinks.

use std::path::{Component, Path, PathBuf};

use super::loop_state::lexical_normalize;

/// How many links that lead to nothing are followed, one after the other.
const MAX_DANGLING_LINKS: u8 = 16;

/// The places that `path` stands for, seen from `working_dir`: the one it names,
/// and the one where the system ends up, if a symlink leads elsewhere.
///
/// Each place comes with its spellings, the one to show and store first: relative
/// to `working_dir` (`/`-separated) if it is inside, then absolute. A folder also
/// has them with a `/` at the end, so that `secrets/**` matches `secrets`.
#[must_use]
pub fn places(working_dir: &Path, path: &str) -> Vec<Vec<String>> {
    let working_dir = std::path::absolute(working_dir).unwrap_or_else(|_| working_dir.into());
    let full = working_dir.join(path);
    let roots = [
        plain(&lexical_normalize(&working_dir)),
        plain(&real_place(&working_dir, MAX_DANGLING_LINKS)),
    ];
    let is_folder = path.ends_with('/') || full.is_dir();
    let mut places: Vec<_> = [
        lexical_normalize(&full),
        real_place(&full, MAX_DANGLING_LINKS),
    ]
    .iter()
    .map(|place| spellings(&plain(place), &roots, is_folder))
    .collect();
    places.dedup();
    places
}

/// The spellings of one place, see [`places`].
fn spellings(place: &Path, roots: &[PathBuf], is_folder: bool) -> Vec<String> {
    let relative = roots.iter().find_map(|root| place.strip_prefix(root).ok());
    let relative = relative.map(|relative| {
        let names: Vec<_> = relative
            .components()
            .map(|name| name.as_os_str().to_string_lossy())
            .collect();
        if names.is_empty() {
            ".".to_string()
        } else {
            names.join("/")
        }
    });
    let mut all: Vec<_> = relative
        .into_iter()
        .chain([place.to_string_lossy().into_owned()])
        .collect();
    if is_folder {
        let folders: Vec<_> = all
            .iter()
            .filter(|spelling| *spelling != "." && !spelling.ends_with('/'))
            .map(|spelling| format!("{spelling}/"))
            .collect();
        all.extend(folders);
    }
    all
}

/// Where the system ends up when it opens or creates the absolute `path`. It
/// follows a link before it goes up with `..`, and creates the target of a link
/// that leads to nothing; `links` limits how many of those are followed.
fn real_place(path: &Path, links: u8) -> PathBuf {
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
                } else if links > 0
                    && let Ok(target) = place.read_link()
                {
                    place = real_place(&folder.join(target), links - 1);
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
