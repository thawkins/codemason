//! Tests for the `@<path>` include directive in instruction files
//! (`AGENTS.md`, `CLAUDE.md`, `.codemason.md`, `INSTRUCTIONS.md`).
//!
//! The `@<path>` mechanism is a C/C++ `#include`-style feature for making
//! instruction files modular: a line like `@docs/conventions.md`
//! is replaced in-place by the contents of the referenced file. The `@`
//! must appear in the first column; a leading `@@` escapes to a literal
//! `@` character.
//!
//! These tests exercise the behaviour end-to-end through the public
//! `collect_agents_md_content_with_discovery` loader, which is where
//! `@<path>` expansion is wired in.

#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use tempfile::TempDir;

/// Load the discovered instruction file for a working dir and return its
/// expanded content.
fn load(dir: &std::path::Path) -> String {
    let (content, _discovery) =
        codemason_agent::agent::collect_agents_md_content_with_discovery(dir);
    content
}

/// A simple `@<path>` include is replaced by the included file's content.
#[test]
fn test_simple_include_expansion() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(
        dir.path().join("conventions.md"),
        "Be excellent to each other.\n",
    )
    .unwrap();
    fs::write(dir.path().join("AGENTS.md"), "# Rules\n\n@conventions.md\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("Be excellent to each other."));
    assert!(!content.contains("@conventions.md"));
}

/// Includes are transitive: A includes B includes C, and C's content
/// appears in the final expansion.
#[test]
fn test_nested_transitive_include() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("c.md"), "from C\n").unwrap();
    fs::write(dir.path().join("b.md"), "from B\n@c.md\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "from A\n@b.md\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("from A"));
    assert!(content.contains("from B"));
    assert!(content.contains("from C"));
}

/// A direct self-include is detected as a cycle and skipped with a marker.
#[test]
fn test_cycle_direct_self_include() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "start\n@AGENTS.md\nend\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("start"));
    assert!(content.contains("end"));
    assert!(content.contains("include cycle skipped"));
}

/// A mutual include (A<->B) is detected and does not loop forever.
#[test]
fn test_cycle_mutual_include() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("a.md"), "A\n@b.md\n").unwrap();
    fs::write(dir.path().join("b.md"), "B\n@a.md\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "@a.md\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains('A'));
    assert!(content.contains('B'));
    // The second include of a.md (from within b.md) is skipped.
    assert!(content.contains("include cycle skipped"));
}

/// A missing included file produces a marker comment, not a panic.
#[test]
fn test_missing_include_emits_marker() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(
        dir.path().join("AGENTS.md"),
        "# Rules\n@does-not-exist.md\n",
    )
    .unwrap();

    let content = load(dir.path());
    assert!(content.contains("include missing: does-not-exist.md"));
    assert!(content.contains("# Rules"));
}

/// An `@<path>` that resolves outside the allowed roots via `..` is
/// rejected with a marker and its content is NOT inlined.
#[test]
fn test_path_escape_rejected() {
    let dir = crate::test_temp_dir().unwrap();
    let outside = crate::test_temp_dir().unwrap();
    fs::write(outside.path().join("secret.md"), "TOP SECRET\n").unwrap();

    // Build a `../<outside_dir_name>/secret.md` path from the working dir.
    let outside_name = outside
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let relative = format!("../{outside_name}/secret.md");

    fs::write(dir.path().join("AGENTS.md"), format!("@{relative}\n")).unwrap();

    let content = load(dir.path());
    assert!(content.contains("include rejected (outside project)"));
    assert!(!content.contains("TOP SECRET"));
}

/// An absolute include path is rejected outright.
#[test]
fn test_absolute_path_rejected() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "@/etc/hostname\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("include rejected (absolute path)"));
}

/// The same file may be included by two *sibling* files without being
/// treated as a cycle (diamond include is fine).
#[test]
fn test_diamond_include_is_not_a_cycle() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("shared.md"), "SHARED\n").unwrap();
    fs::write(dir.path().join("left.md"), "LEFT\n@shared.md\n").unwrap();
    fs::write(dir.path().join("right.md"), "RIGHT\n@shared.md\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "@left.md\n@right.md\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("LEFT"));
    assert!(content.contains("RIGHT"));
    // SHARED appears once per include site (two times total).
    assert_eq!(content.matches("SHARED").count(), 2);
    assert!(!content.contains("cycle skipped"));
}

/// A directive that appears as part of a markdown heading line is left
/// untouched (no false-positive expansion) because `@` is not in column 0.
#[test]
fn test_directive_inside_heading_left_untouched() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(
        dir.path().join("AGENTS.md"),
        "## The @mention mechanism is great\n",
    )
    .unwrap();

    let content = load(dir.path());
    assert!(content.contains("## The @mention mechanism is great"));
}

/// A leading `@@` escape sequence collapses to a single literal `@` and is
/// NOT treated as an include directive.
#[test]
fn test_leading_double_at_escapes_to_literal() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("conventions.md"), "INCLUDED\n").unwrap();
    fs::write(
        dir.path().join("AGENTS.md"),
        // First line escapes to literal `@conventions.md` (not an include);
        // second line is a real include.
        "@@conventions.md\n@conventions.md\n",
    )
    .unwrap();

    let content = load(dir.path());
    // The escaped line appears verbatim as `@conventions.md`.
    assert!(
        content.contains("@@conventions.md") || content.contains("\n@conventions.md\n"),
        "escaped literal line preserved: {content}"
    );
    // The real include pulled in the file content.
    assert!(content.contains("INCLUDED"));
}

/// An `@` directive with leading whitespace is NOT expanded (the `@` must
/// be in the first column).
#[test]
fn test_indented_at_is_not_a_directive() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("conventions.md"), "SHOULD NOT APPEAR\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "  @conventions.md\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("@conventions.md"));
    assert!(!content.contains("SHOULD NOT APPEAR"));
}

/// A double-quoted target allows spaces in the path.
#[test]
fn test_quoted_include_with_spaces() {
    let dir = crate::test_temp_dir().unwrap();
    fs::write(dir.path().join("with spaces.md"), "QUOTED CONTENT\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "@\"with spaces.md\"\n").unwrap();

    let content = load(dir.path());
    assert!(content.contains("QUOTED CONTENT"));
    assert!(!content.contains("@\"with spaces.md\""));
}

/// An include path resolves relative to the *included* file's directory,
/// not always the project root.
#[test]
fn test_relative_path_resolves_from_included_file_dir() {
    let dir = crate::test_temp_dir().unwrap();
    fs::create_dir_all(dir.path().join("docs").join("sub")).unwrap();
    fs::write(
        dir.path().join("docs").join("sub").join("leaf.md"),
        "LEAF\n",
    )
    .unwrap();
    fs::write(dir.path().join("docs").join("index.md"), "@sub/leaf.md\n").unwrap();
    fs::write(dir.path().join("AGENTS.md"), "@docs/index.md\n").unwrap();

    let content = load(dir.path());
    assert!(
        content.contains("LEAF"),
        "relative include from sub-dir: {content}"
    );
}

/// A line that is `@` and a lone quote is an empty quoted path: it stays
/// literal, like `@""`, and the rest of the file still loads (deep-refactor
/// audit 2026-12-05, AG3-03). It used to slice `[1..0]` and panic, which the
/// agent loop swallowed, dropping every project instruction from the prompt.
#[test]
fn test_lone_quote_include_stays_literal() {
    // Scratch under the workspace's git-ignored `target/temp` (AGENTS.md:
    // no `/tmp`). The markers are unique so text an enclosing instruction
    // file might contribute cannot satisfy the assertions.
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_instruction_includes");
    fs::create_dir_all(&scratch).unwrap();
    for line in ["@\"", "@'"] {
        let dir = TempDir::new_in(&scratch).unwrap();
        fs::write(
            dir.path().join("AGENTS.md"),
            format!("lone-quote-marker-before\n{line}\nlone-quote-marker-after\n"),
        )
        .unwrap();

        let content = load(dir.path());
        assert!(
            content.contains("lone-quote-marker-before"),
            "{line}: {content}"
        );
        assert!(
            content.contains(&format!("\n{line}\n")),
            "{line} is kept literally: {content}"
        );
        assert!(
            content.contains("lone-quote-marker-after"),
            "{line}: {content}"
        );
    }
}

/// Restores `XDG_CONFIG_HOME` when the test ends.
struct XdgGuard(Option<OsString>);

impl XdgGuard {
    fn set(path: &std::path::Path) -> Self {
        let saved = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: process-global mutation, serialised by `#[serial]` and the
        // crate-wide env lock held for this guard's lifetime.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", path) };
        Self(saved)
    }
}

impl Drop for XdgGuard {
    fn drop(&mut self) {
        // SAFETY: restores the value saved before this test mutated it, under
        // the same serialisation.
        unsafe {
            match &self.0 {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
    }
}

/// A project instruction file cannot include a file in the user-global
/// codemason config dir by walking `..` out of the project: a project file's
/// only allowed include root is the project itself.
#[test]
#[serial_test::serial]
fn test_project_include_cannot_reach_global_config_dir() {
    let _lock = crate::global_env_lock();
    let root = crate::test_temp_dir().unwrap();
    let project = root.path().join("proj");
    let xdg = root.path().join("xdg");
    let global_dir = xdg.join("codemason");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&global_dir).unwrap();
    fs::write(
        global_dir.join("codemason.json"),
        "{\"secret\":\"TOP SECRET GLOBAL\"}\n",
    )
    .unwrap();
    let _guard = XdgGuard::set(&xdg);
    fs::write(
        project.join("AGENTS.md"),
        "project-marker\n@../xdg/codemason/codemason.json\n",
    )
    .unwrap();

    let content = load(&project);
    assert!(content.contains("project-marker"));
    assert!(
        content.contains("include rejected (outside project)"),
        "escape into the global config dir must be rejected: {content}"
    );
    assert!(
        !content.contains("TOP SECRET GLOBAL"),
        "global config content must not be inlined: {content}"
    );
}

/// F174: a non-cyclic include chain deeper than `MAX_INCLUDE_DEPTH` (16) is
/// cut at the depth cap with the rejection marker instead of recursing further.
#[test]
fn test_include_chain_stops_at_max_depth() {
    let dir = crate::test_temp_dir().unwrap();
    // n1 -> n2 -> ... -> n17, with AGENTS.md including n1. The include of n17
    // is attempted at depth 16, so the depth guard must reject it.
    for i in 1..=17 {
        let body = if i < 17 {
            format!("depth-{i}\n@n{}.md\n", i + 1)
        } else {
            format!("depth-{i}\n")
        };
        fs::write(dir.path().join(format!("n{i}.md")), body).unwrap();
    }
    fs::write(dir.path().join("AGENTS.md"), "root\n@n1.md\n").unwrap();

    let content = load(dir.path());
    assert!(
        content.contains("depth-16"),
        "content up to the depth cap must be included: {content}"
    );
    assert!(
        !content.contains("depth-17"),
        "content past the depth cap must not be expanded: {content}"
    );
    assert!(
        content.contains("<!-- include rejected (max depth 16 exceeded): n17.md -->"),
        "the depth cap must emit the rejection marker: {content}"
    );
}
