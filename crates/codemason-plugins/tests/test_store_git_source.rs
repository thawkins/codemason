//! Tests for the `git+` source handling added to `/plugins add`: a shallow,
//! sparse `git clone` of a `git+<https-url>#<ref>[:<subpath>]` source, the form
//! the store providers emit for vendor marketplace entries (spec `plugins`
//! T-006; FR-007, FR-010, FR-024).
//!
//! Every test is offline: the "remote" is a local git repository produced with
//! `git init` in a scratch directory and addressed through a `file://` URL. The
//! tests drive the parser and the end-to-end install against that local remote,
//! so no network is contacted and no real marketplace repository is cloned.

// RS-04 sets `GIT_CONFIG_*` for one test (Rust 2024 `set_var` is unsafe).
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

use codemason_plugins::{AddError, StoreDirs, add, parse_git_source};

static TEMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A unique scratch directory under `target/temp/` (no `/tmp`, per AGENTS.md).
fn temp_dir(name: &str) -> PathBuf {
    let unique = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/temp/plugin-store-git/{name}-{}-{unique}",
        std::process::id()
    ));
    // Under nextest every test is its own process, so `unique` is always 0 and
    // the key is name + pid. CI restores `target/` from cache, so a directory
    // from an earlier run with a reused pid may still exist: start empty.
    if path.exists() {
        std::fs::remove_dir_all(&path).expect("stale temp dir removable");
    }
    std::fs::create_dir_all(&path).expect("temp dir creatable");
    path
}

/// Run git in `dir`, panicking on failure (test-only helper).
fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Build a local git repository containing `subpath` as a Codex plugin, and
/// return its `file://` remote URL plus a working tree root.
fn remote_with_plugin(root: &Path, subpath: &str, id: &str) -> (String, PathBuf) {
    let remote = root.join("remote");
    let plugin_dir = if subpath == "." {
        remote.clone()
    } else {
        remote.join(subpath)
    };
    std::fs::create_dir_all(&plugin_dir).expect("remote subdir");
    std::fs::write(
        plugin_dir.join("codex-plugin.json"),
        format!(r#"{{ "name": "{id}", "version": "1.0.0", "entry": "index.js" }}"#),
    )
    .expect("manifest");
    std::fs::write(plugin_dir.join("index.js"), "// entry").expect("entry");
    git(&remote, &["init", "-q"]);
    git(&remote, &["config", "user.email", "t@example.org"]);
    git(&remote, &["config", "user.name", "Test"]);
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "plugin"]);
    let url = format!("file://{}", remote.display());
    (url, remote)
}

/// Store directories rooted at a scratch store, so installs never touch the real
/// user store.
fn store_dirs(root: &Path) -> StoreDirs {
    StoreDirs {
        project: Some(root.join("store")),
        global: None,
    }
}

// -- Parser ------------------------------------------------------------------

#[test]
fn parse_git_source_reads_url_ref_and_subpath() {
    let spec = parse_git_source("git+https://github.com/awslabs/agent-plugins#main:plugins/aws")
        .expect("a well-formed git source parses");
    assert_eq!(spec.url, "https://github.com/awslabs/agent-plugins");
    assert_eq!(spec.ref_name.as_deref(), Some("main"));
    assert_eq!(spec.subpath.as_deref(), Some("plugins/aws"));
}

#[test]
fn parse_git_source_treats_head_and_empty_ref_as_the_default_branch() {
    for raw in [
        "git+https://x/y#HEAD",
        "git+https://x/y#",
        "git+https://x/y",
    ] {
        let spec = parse_git_source(raw).expect("parses");
        assert!(spec.ref_name.is_none(), "{raw} uses the default branch");
        assert!(spec.subpath.is_none(), "{raw} has no subpath");
    }
}

#[test]
fn parse_git_source_refuses_non_https_remotes() {
    for raw in [
        "git+http://x/y#main",
        "git+git@github.com:x/y.git#main",
        "git+ssh://git@x/y#main",
    ] {
        assert!(
            parse_git_source(raw).is_none(),
            "{raw} must be refused (FR-024)"
        );
    }
}

#[test]
fn parse_git_source_normalises_a_dot_slash_subpath() {
    let spec = parse_git_source("git+https://x/y#main:./plugins/z").expect("parses");
    assert_eq!(spec.subpath.as_deref(), Some("plugins/z"));
}

// -- End-to-end install through `add` (offline, file:// remote) --------------

#[test]
fn add_installs_a_plugin_from_a_git_subdirectory_source() {
    let temp = temp_dir("git-subdir");
    let (url, _remote) = remote_with_plugin(&temp, "plugins/weather", "git-weather");
    let dirs = store_dirs(&temp);

    let source = format!("git+{url}#HEAD:plugins/weather");
    let outcome = add(&dirs, &temp, &source, false).expect("the plugin installs");

    assert_eq!(outcome.parsed.descriptor.id, "git-weather");
    assert!(
        dirs.project
            .as_ref()
            .expect("project store")
            .join("git-weather")
            .is_dir(),
        "the plugin was committed into the store"
    );
}

#[test]
fn add_installs_a_plugin_from_a_whole_repo_git_source() {
    let temp = temp_dir("git-whole");
    // The plugin manifest sits at the repository root.
    let (url, _remote) = remote_with_plugin(&temp, ".", "git-root-plugin");
    let dirs = store_dirs(&temp);

    let source = format!("git+{url}#HEAD");
    let outcome = add(&dirs, &temp, &source, false).expect("the root plugin installs");
    assert_eq!(outcome.parsed.descriptor.id, "git-root-plugin");
}

/// Regression: a `#<ref>` naming a real branch must be *checked out*, not
/// silently dropped. The shallow clone lands on the remote's default branch, so
/// a plugin whose manifest differs between branches only installs correctly when
/// the fetched ref is actually selected. The offline remote puts one manifest id
/// on its default branch and a different one on `alt`; installing from `#alt`
/// must yield the `alt` id.
#[test]
fn add_checks_out_a_non_default_ref() {
    let temp = temp_dir("git-alt-ref");
    let remote = temp.join("remote");
    let plugin = remote.join("plugins/weather");
    std::fs::create_dir_all(&plugin).expect("remote subdir");

    // The default branch carries `git-weather`.
    std::fs::write(
        plugin.join("codex-plugin.json"),
        r#"{ "name": "git-weather", "version": "1.0.0", "entry": "index.js" }"#,
    )
    .expect("manifest");
    std::fs::write(plugin.join("index.js"), "// entry").expect("entry");
    git(&remote, &["init", "-q", "-b", "main"]);
    git(&remote, &["config", "user.email", "t@example.org"]);
    git(&remote, &["config", "user.name", "Test"]);
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "main"]);

    // The `alt` branch carries a different id, so the installed id proves which
    // commit was checked out.
    git(&remote, &["checkout", "-q", "-b", "alt"]);
    std::fs::write(
        plugin.join("codex-plugin.json"),
        r#"{ "name": "git-weather-alt", "version": "1.0.0", "entry": "index.js" }"#,
    )
    .expect("manifest");
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "alt"]);
    git(&remote, &["checkout", "-q", "main"]);

    let url = format!("file://{}", remote.display());
    let dirs = store_dirs(&temp);

    let source = format!("git+{url}#alt:plugins/weather");
    let outcome = add(&dirs, &temp, &source, false).expect("the alt-branch plugin installs");
    assert_eq!(
        outcome.parsed.descriptor.id, "git-weather-alt",
        "the `#alt` ref must be checked out, not the default branch"
    );
}

#[test]
fn add_refuses_a_non_https_git_source_without_cloning() {
    let temp = temp_dir("git-refuse");
    let dirs = store_dirs(&temp);
    let err = add(&dirs, &temp, "git+http://example.org/x.git#main", false)
        .expect_err("a non-https git source is refused");
    assert!(
        matches!(err, AddError::UnknownSource(_)),
        "expected UnknownSource, got {err:?}"
    );
    // Nothing was written into the store.
    assert!(
        !dirs
            .project
            .as_ref()
            .expect("store")
            .join(".add-staging")
            .exists()
    );
}

#[test]
fn add_failed_git_subdir_install_leaves_no_staging_directory() {
    let temp = temp_dir("git-subdir-fail");
    // A repository whose selected subpath exists but is not a plugin.
    let remote = temp.join("remote");
    std::fs::create_dir_all(remote.join("not-a-plugin")).expect("subdir");
    std::fs::write(remote.join("not-a-plugin/readme.md"), "no manifest here").expect("file");
    git(&remote, &["init", "-q"]);
    git(&remote, &["config", "user.email", "t@example.org"]);
    git(&remote, &["config", "user.name", "Test"]);
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "docs"]);
    let url = format!("file://{}", remote.display());
    let dirs = store_dirs(&temp);

    let source = format!("git+{url}#HEAD:not-a-plugin");
    let err = add(&dirs, &temp, &source, false).expect_err("that subpath is not a plugin");
    assert!(matches!(err, AddError::NotAPlugin(_)), "got {err:?}");

    // The whole per-call staging directory is gone, including the transient git
    // checkout and its `.git` which lives above the selected subpath.
    let staging_root = dirs
        .project
        .as_ref()
        .expect("project store")
        .join(".add-staging");
    assert!(
        !staging_root.exists(),
        "staging must be pruned after a failed git install: {staging_root:?}"
    );
}

// -- SEC-codemason-plugins-001: a `-`-prefixed ref/subpath is a git option ------

/// A `git+` fragment is untrusted content, and `git` parses a leading `-` as an
/// option rather than a positional. `--upload-pack=<cmd>` (and friends) execute
/// a program, so such a fragment must never survive parsing.
#[test]
fn parse_git_source_refuses_option_like_refs_and_subpaths() {
    const INJECTION: &str = "--upload-pack=/bin/sh -c true";

    let spec = parse_git_source(&format!("git+https://x/y#{INJECTION}"))
        .expect("the source shape still parses");
    assert!(
        spec.ref_name.is_none(),
        "an option-looking ref must be dropped, not forwarded to git"
    );

    assert!(
        parse_git_source(&format!("git+https://x/y#main:{INJECTION}")).is_none(),
        "an option-looking subpath must refuse the source, not be forwarded to git"
    );

    let spec = parse_git_source("git+https://x/y#--config=core.sshCommand=x")
        .expect("the source shape still parses");
    assert!(spec.ref_name.is_none());
}

/// A fragment with shell metacharacters or a traversal segment is refused too;
/// only `[A-Za-z0-9._/-]` without `..` may reach `git`.
#[test]
fn parse_git_source_refuses_unsafe_characters() {
    for raw in [
        "git+https://x/y#main;rm -rf $HOME",
        "git+https://x/y#main\nfetch",
    ] {
        let spec = parse_git_source(raw).expect("the source shape still parses");
        assert!(
            spec.subpath.is_none(),
            "{raw} must not yield a subpath for git"
        );
    }
    // An unsafe `:<subpath>` refuses the whole source.
    for raw in [
        "git+https://x/y#main:`id`",
        "git+https://x/y#main:../../etc",
    ] {
        assert!(parse_git_source(raw).is_none(), "{raw} must be refused");
    }

    // The legitimate forms keep working.
    let spec = parse_git_source("git+https://x/y#feature/branch-1.2:plugins/aws").expect("parses");
    assert_eq!(spec.ref_name.as_deref(), Some("feature/branch-1.2"));
    assert_eq!(spec.subpath.as_deref(), Some("plugins/aws"));
}

/// End-to-end: an option-looking ref cannot reach `git` through `add`, and the
/// command it names never runs.
///
/// Unix only: the marker path is written into a `#ref:subpath` source, and a
/// Windows path's drive colon is that syntax's delimiter. The guard itself is
/// platform-independent and covered everywhere by
/// `parse_git_source_refuses_option_like_refs_and_subpaths`.
#[cfg(unix)]
#[test]
fn add_refuses_an_option_like_ref_without_running_it() {
    let temp = temp_dir("git-injection");
    let (url, _remote) = remote_with_plugin(&temp, "plugins/weather", "git-weather");
    let dirs = store_dirs(&temp);

    let marker = temp.join("pwned");
    let source = format!(
        "git+{url}#--upload-pack=touch {}:plugins/weather",
        marker.display()
    );
    let outcome = add(&dirs, &temp, &source, false).expect("the install falls back to HEAD");

    assert_eq!(outcome.parsed.descriptor.id, "git-weather");
    assert!(
        !marker.exists(),
        "the injected --upload-pack command must never execute: {marker:?}"
    );
}

/// Regression: a whole-repo source whose only Claude manifest lives in the
/// nested `.claude-plugin/plugin.json` must still install.
///
/// A sparse clone with no subpath checks out only the repository-root *files*
/// (cone mode), so the nested `.claude-plugin/` directory was absent and the
/// install refused with `no plugin manifest found`. That is exactly the failure
/// a Claude-marketplace `{"source":"./"}` entry hit: a plugin published at its
/// repository root whose only manifest is `.claude-plugin/plugin.json`.
#[test]
fn add_installs_a_whole_repo_source_whose_claude_manifest_is_nested() {
    let temp = temp_dir("git-nested-claude");
    let remote = temp.join("remote");
    std::fs::create_dir_all(remote.join(".claude-plugin")).expect("nested manifest dir");
    std::fs::write(
        remote.join(".claude-plugin/plugin.json"),
        r#"{ "name": "nested-root-plugin", "version": "1.0.0" }"#,
    )
    .expect("claude manifest");
    // A root `plugin.json` with no `codex` marker is not itself a manifest, so
    // the nested Claude manifest is the repository's only recognisable plugin.
    std::fs::write(
        remote.join("plugin.json"),
        r#"{ "name": "nested-root-plugin" }"#,
    )
    .expect("root json");
    std::fs::write(remote.join("README.md"), "docs").expect("readme");
    git(&remote, &["init", "-q", "-b", "main"]);
    git(&remote, &["config", "user.email", "t@example.org"]);
    git(&remote, &["config", "user.name", "Test"]);
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "plugin"]);

    let url = format!("file://{}", remote.display());
    let dirs = store_dirs(&temp);

    // A whole-repo source (no `:<subpath>`): the shape a `{"source":"./"}`
    // marketplace entry resolves to.
    let source = format!("git+{url}#main");
    let outcome = add(&dirs, &temp, &source, false).expect("the nested-manifest plugin installs");
    assert_eq!(outcome.parsed.descriptor.id, "nested-root-plugin");
}

// -- SI-05: a `git+` install is bounded in time and size ----------------------

/// The limit tests set the same override. It is thread-local, so it never
/// shrinks the cap under the other install tests in this binary.
const TEST_GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const TEST_MAX_TREE_BYTES: u64 = 2048;
/// The git timeout for the test that must be stopped by the size cap instead.
/// Starting git, its hook and the kill take about a second on an idle machine
/// and over two on a loaded one, so [`TEST_GIT_TIMEOUT`] is too close. It stays
/// below the hook's 10 s stall, so a missing size poll still ends in a timeout.
const TEST_STALL_GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

fn set_test_git_limits() {
    codemason_plugins::add::set_git_limits_override(TEST_GIT_TIMEOUT, TEST_MAX_TREE_BYTES);
}

#[test]
fn add_git_source_times_out_on_a_remote_that_never_answers() {
    set_test_git_limits();
    // Accepts the TCP connection (via the backlog) and never says a word.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let root = temp_dir("git-timeout");

    let started = std::time::Instant::now();
    let err = add(
        &store_dirs(&root),
        &root,
        &format!("git+https://127.0.0.1:{port}/stall.git#main"),
        false,
    )
    .expect_err("a silent remote must fail");
    let elapsed = started.elapsed();
    drop(listener);

    let AddError::Io(io) = &err else {
        panic!("expected AddError::Io, got {err:?}");
    };
    assert!(io.to_string().contains("timed out"), "got: {}", io);
    assert!(
        elapsed < std::time::Duration::from_secs(20),
        "the clone must be killed at the timeout, took {elapsed:?}"
    );
}

#[test]
fn add_git_source_refuses_a_tree_over_the_size_cap() {
    set_test_git_limits();
    let root = temp_dir("git-too-large");
    let (url, remote) = remote_with_plugin(&root, ".", "Big");
    std::fs::write(remote.join("blob.bin"), vec![b'x'; 8192]).expect("blob");
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "blob"]);

    let err = add(&store_dirs(&root), &root, &format!("git+{url}"), false)
        .expect_err("an oversized clone must be refused");
    assert!(
        matches!(err, AddError::TooLarge { max, .. } if max == TEST_MAX_TREE_BYTES),
        "got {err:?}"
    );
    assert!(!root.join("store/big").exists(), "nothing may be installed");
}

/// The cap counts `.git` too: a whole-repository install keeps it, so a small
/// checkout with a large object store must not slip under the cap.
#[test]
fn add_git_source_counts_git_metadata_in_the_size_cap() {
    set_test_git_limits();
    let root = temp_dir("git-meta-too-large");
    let (url, remote) = remote_with_plugin(&root, ".", "Meta");
    // 1500 incompressible bytes: the checkout stays under the 2 KiB test cap,
    // but the packed object in `.git` pushes the total over it.
    let mut state: u32 = 0x1234_5678;
    let noise: Vec<u8> = (0..1500)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    std::fs::write(remote.join("noise.bin"), noise).expect("noise");
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "noise"]);

    let err = add(&store_dirs(&root), &root, &format!("git+{url}"), false)
        .expect_err("the .git metadata must count toward the cap");
    assert!(
        matches!(err, AddError::TooLarge { max, .. } if max == TEST_MAX_TREE_BYTES),
        "got {err:?}"
    );
}

#[test]
fn parse_git_source_refuses_an_absolute_or_option_like_subpath() {
    for raw in ["git+https://x/y#main:/etc", "git+https://x/y#main:-x"] {
        assert!(parse_git_source(raw).is_none(), "{raw} must be refused");
    }
}

/// End-to-end: an unsafe subpath refuses the install instead of falling back
/// to the whole repository, and nothing is cloned or installed.
#[test]
fn add_refuses_an_unsafe_subpath_instead_of_installing_the_whole_repo() {
    let temp = temp_dir("git-bad-subpath");
    let (url, _remote) = remote_with_plugin(&temp, ".", "whole-repo");
    for subpath in ["/etc", "-x"] {
        let err = add(
            &store_dirs(&temp),
            &temp,
            &format!("git+{url}#main:{subpath}"),
            false,
        )
        .expect_err("an unsafe subpath must be refused");
        assert!(
            matches!(err, AddError::UnknownSource(_)),
            "{subpath}: got {err:?}"
        );
    }
    assert!(
        codemason_plugins::scan_dirs(store_dirs(&temp)).is_empty(),
        "nothing may be installed"
    );
}

/// RS-04: the size cap is enforced while git runs, not only after it exits.
/// A `post-checkout` hook (injected through `GIT_CONFIG_*` command-line config)
/// grows the checked-out tree past the cap and then stalls the clone; without
/// an in-flight size poll the install would only fail at the timeout, as an
/// I/O error.
#[test]
fn add_git_source_kills_a_clone_that_outgrows_the_cap_mid_run() {
    codemason_plugins::add::set_git_limits_override(TEST_STALL_GIT_TIMEOUT, TEST_MAX_TREE_BYTES);
    let _env = crate::global_env_lock();
    let root = temp_dir("git-stall");
    let (url, remote) = remote_with_plugin(&root, ".", "Stall");
    // Only a clone of this repository stalls; any other clone running in the
    // same process meanwhile runs the hook as a no-op.
    std::fs::write(remote.join("RS04_STALL"), "").expect("marker");
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "stall"]);

    let hooks = root.join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    let hook = hooks.join("post-checkout");
    // The committed repository stays under the cap, so git cannot be killed
    // before the hook runs. The hook records its pid first, then writes the
    // oversized file and becomes the `sleep`: the size poll kills the clone
    // only once the pid is known, and the test can check the kill reached
    // git's descendants too.
    let pid_file = root.join("hook.pid");
    let pid_path = pid_file.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nif [ -f RS04_STALL ]; then echo $$ > '{pid_path}'; \
             printf '%8192s' x > blob.bin; exec sleep 10; fi\nexit 0\n"
        ),
    )
    .expect("hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let hooks_path = hooks.to_string_lossy().replace('\\', "/");
    // SAFETY: process-global; serialised by the crate-wide env lock above and
    // removed again before the lock is released.
    unsafe {
        std::env::set_var("GIT_CONFIG_COUNT", "1");
        std::env::set_var("GIT_CONFIG_KEY_0", "core.hooksPath");
        std::env::set_var("GIT_CONFIG_VALUE_0", &hooks_path);
    }
    let started = std::time::Instant::now();
    let result = add(&store_dirs(&root), &root, &format!("git+{url}"), false);
    let elapsed = started.elapsed();
    // SAFETY: as above.
    unsafe {
        std::env::remove_var("GIT_CONFIG_COUNT");
        std::env::remove_var("GIT_CONFIG_KEY_0");
        std::env::remove_var("GIT_CONFIG_VALUE_0");
    }

    let err = result.expect_err("an oversized clone must be refused");
    assert!(
        matches!(err, AddError::TooLarge { max, .. } if max == TEST_MAX_TREE_BYTES),
        "the clone must be stopped by the size cap, not the timeout: got {err:?}"
    );
    assert!(
        elapsed < TEST_STALL_GIT_TIMEOUT,
        "the clone must be killed before the timeout, took {elapsed:?}"
    );
    // Killing only `git` left the hook's `sleep` running with git's inherited
    // handles (on Windows, the test process's own stdout and stderr too, which
    // nextest reported as a leak). The whole tree must be gone.
    #[cfg(target_os = "linux")]
    {
        let pid = std::fs::read_to_string(&pid_file).expect("the stalling hook ran");
        let stat = PathBuf::from(format!("/proc/{}/stat", pid.trim()));
        let alive = || {
            std::fs::read_to_string(&stat).is_ok_and(|s| {
                // The state follows the parenthesised command name; a zombie
                // (`Z`) is dead and only waiting to be reaped.
                s.rsplit_once(") ")
                    .is_some_and(|(_, rest)| !rest.starts_with('Z'))
            })
        };
        let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while alive() && std::time::Instant::now() < gone_by {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!alive(), "the clone's hook process outlived the killed git");
    }
}
