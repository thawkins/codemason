//! Plugin store root resolution tests (spec `plugins` FR-001).
//!
//! A store is project state (`<project root>/.codemason/plugins`), but the
//! directory a session runs in is not always the project root: a session
//! created with a branch runs in a linked `git worktree`, which has no
//! `.codemason/` of its own. [`project_store_root`] maps such a directory to the
//! checkout the store lives in so every plugin surface (skills, commands, MCP
//! servers, `/plugins`) reads one store.

mod support;

use support::TempTree;

use std::path::{Path, PathBuf};

use codemason_plugins::{project_store_root, store_dirs};

/// `path` with symlinks resolved, so assertions hold on a system where
/// `target/temp` itself is reached through one.
fn canon(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Write a linked worktree's `.git` file pointing at `gitdir`.
fn write_gitfile(worktree: &Path, gitdir: &str) {
    std::fs::create_dir_all(worktree).expect("worktree dir");
    std::fs::write(worktree.join(".git"), format!("gitdir: {gitdir}\n")).expect(".git file");
}

#[test]
fn project_store_root_keeps_a_main_checkout_root() {
    let tree = TempTree::new("root-main");
    std::fs::create_dir_all(tree.path().join(".git")).expect(".git dir");

    assert_eq!(
        project_store_root(tree.path()),
        tree.path(),
        "a checkout with a `.git` directory is its own project root"
    );
}

#[test]
fn project_store_root_leaves_a_directory_that_is_not_a_worktree_alone() {
    let tree = TempTree::new("root-subdir");
    std::fs::create_dir_all(tree.path().join(".git")).expect(".git dir");
    let nested = tree.path().join("crates").join("inner");
    std::fs::create_dir_all(&nested).expect("nested dir");

    assert_eq!(
        project_store_root(&nested),
        nested,
        "only a linked worktree is remapped; any other session directory is its own project root"
    );
}

#[test]
fn project_store_root_maps_a_linked_worktree_to_its_main_checkout() {
    let tree = TempTree::new("root-worktree");
    let main = tree.path().join("main");
    let gitdir = main.join(".git").join("worktrees").join("cnp");
    std::fs::create_dir_all(&gitdir).expect("worktree gitdir");
    let worktree = tree.path().join("session-worktree");
    write_gitfile(&worktree, &gitdir.display().to_string());

    assert_eq!(
        project_store_root(&worktree),
        canon(&main),
        "a linked worktree reads the store of the checkout it was created from"
    );
}

#[test]
fn project_store_root_resolves_a_relative_gitdir() {
    let tree = TempTree::new("root-worktree-relative");
    let main = tree.path().join("main");
    std::fs::create_dir_all(main.join(".git").join("worktrees").join("session"))
        .expect("worktree gitdir");
    let worktree = tree.path().join("session-worktree");
    // `git worktree add` with `worktree.useRelativePaths` writes the gitdir
    // relative to the worktree itself.
    write_gitfile(&worktree, "../main/.git/worktrees/session");

    assert_eq!(
        project_store_root(&worktree),
        canon(&main),
        "a relative gitdir resolves against the worktree"
    );
}

#[test]
fn project_store_root_keeps_a_submodule_its_own_project() {
    let tree = TempTree::new("root-submodule");
    let superproject = tree.path().join("super");
    std::fs::create_dir_all(superproject.join(".git").join("modules").join("lib"))
        .expect("modules dir");
    let submodule = superproject.join("lib");
    let gitdir = superproject.join(".git").join("modules").join("lib");
    write_gitfile(&submodule, &gitdir.display().to_string());

    assert_eq!(
        project_store_root(&submodule),
        submodule,
        "a submodule is a project of its own, not its superproject"
    );
}

#[test]
fn store_dirs_anchors_the_project_leg_on_the_project_root() {
    let tree = TempTree::new("root-store-leg");
    let main = tree.path().join("main");
    let gitdir = main.join(".git").join("worktrees").join("cnp");
    std::fs::create_dir_all(&gitdir).expect("worktree gitdir");
    let worktree = tree.path().join("session-worktree");
    write_gitfile(&worktree, &gitdir.display().to_string());

    let dirs = store_dirs(&worktree, None);

    assert_eq!(
        dirs.project.as_deref(),
        Some(canon(&main).join(".codemason/plugins").as_path()),
        "the project leg of the store is the main checkout's, not the worktree's"
    );
}
