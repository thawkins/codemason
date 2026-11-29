#!/usr/bin/env python3
"""count_functions.py - count Rust function definitions in crate directories.

The counter is syntax-aware rather than line-oriented: the source is first
*masked* (comments, doc comments, string literals, raw strings and char
literals are blanked out in place, so every remaining byte keeps its offset)
and the ``fn`` keyword is then searched for in the masked text.  A ``fn`` token is counted
only when an identifier follows it, which excludes ``fn(i32) -> i32``
function-pointer types, and closures (``|x| ...``) are never ``fn`` items at
all.  ``macro_rules!`` bodies are excluded, because a ``fn`` written there is
an unexpanded token tree, not a visible declaration.

Quick start::

    tools/count_functions.py crates/codemason-config
    tools/count_functions.py crates/codemason-config/src crates/codemason-types/src
    tools/count_functions.py codemason-config=crates/codemason-config/src --json
    tools/count_functions.py . --exclude-tests --exclude-generated
    tools/count_functions.py --self-test

See ``tools/README.md`` for what is and is not counted and the known limits of
the heuristic.  Exit status: 0 on success, 1 when ``--self-test`` fails, 2 on a
usage or I/O error.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

# Directories that hold build products or third-party copies rather than the
# crate's own source.  Only skipped when --exclude-generated is given.
GENERATED_DIRS = {"target", "vendor", "build"}
# How many leading lines are searched for a "// @generated" marker.
GENERATED_HEADER_LINES = 5

IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
FN_RE = re.compile(r"(?<![A-Za-z0-9_])fn(?![A-Za-z0-9_])")
MOD_RE = re.compile(r"(?<![A-Za-z0-9_])mod(?![A-Za-z0-9_])")
MACRO_RULES_RE = re.compile(r"(?<![A-Za-z0-9_])macro_rules(?![A-Za-z0-9_])")

# Tokens that may sit between an item's attributes and its ``fn`` keyword.
ITEM_MODIFIERS = {
    "pub",
    "async",
    "const",
    "unsafe",
    "extern",
    "default",
    "crate",
    "super",
    "self",
    "impl",
}

# Test-runner attributes other than the plain ``#[test]``.
TEST_ATTR_RE = re.compile(r"(?:^|::)(test|rstest|quickcheck|test_case|proptest)$")
CFG_RE = re.compile(r"^cfg\s*(\((?:.|\n)*\))?$")
BARE_TEST_RE = re.compile(r"(?<![A-Za-z0-9_])(test)(?![A-Za-z0-9_])")
FILE_CFG_TEST_RE = re.compile(r"#!\s*\[\s*cfg\s*\(\s*(?:all\s*\(\s*)?test\b")
GENERATED_MARKER_RE = re.compile(r"@generated", re.IGNORECASE)


# --------------------------------------------------------------------------- #
# Masking: blank comments, strings and char literals, keep line structure
# --------------------------------------------------------------------------- #
def _blank(buf: list[str], start: int, end: int) -> None:
    """Blank ``buf[start:end]``, keeping newlines so line numbers survive."""
    for k in range(start, min(end, len(buf))):
        if buf[k] != "\n":
            buf[k] = " "


def _raw_string_end(src: str, i: int) -> int | None:
    """Return the index just past a raw string starting at ``i``, else None.

    Handles ``r".."``, ``r#".."#`` (any hash count) and the ``b``/``c``
    prefixed forms ``br".."`` / ``cr#".."#``.
    """
    n = len(src)
    if i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"):
        return None
    j = i
    if src[j] in "bc":
        j += 1
    if j >= n or src[j] != "r":
        return None
    j += 1
    hashes = 0
    while j < n and src[j] == "#":
        hashes += 1
        j += 1
    if j >= n or src[j] != '"':
        return None
    close = '"' + "#" * hashes
    end = src.find(close, j + 1)
    if end == -1:
        return None
    return end + len(close)


def _string_end(src: str, i: int) -> int:
    """Return the index just past a normal ``"..."`` string starting at ``i``."""
    n = len(src)
    j = i + 1
    while j < n:
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == '"':
            return j + 1
        j += 1
    return n


def _char_literal_end(src: str, i: int) -> int | None:
    """Return the index just past a char literal at ``i``, or None for a lifetime."""
    n = len(src)
    if i + 1 >= n:
        return None
    if src[i + 1] == "\\":
        j = src.find("'", i + 2)
        if j != -1 and j - i <= 12:
            return j + 1
        return None
    if i + 2 < n and src[i + 2] == "'":
        return i + 3
    return None  # a lifetime such as 'a or 'static


def mask_rust(src: str) -> str:
    """Return ``src`` with comments, strings and char literals blanked out.

    The result has the same length and newline positions as ``src``.  Nested
    block comments, doc comments, raw strings and lifetimes are handled.
    """
    buf = list(src)
    n = len(src)
    i = 0
    while i < n:
        c = src[i]
        if c == "/" and i + 1 < n and src[i + 1] == "/":
            j = src.find("\n", i)
            j = n if j == -1 else j
            _blank(buf, i, j)
            i = j
            continue
        if c == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            j = i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth += 1
                    j += 2
                elif src.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            _blank(buf, i, j)
            i = j
            continue
        if c in "rbc":
            end = _raw_string_end(src, i)
            if end is not None:
                _blank(buf, i, end)
                i = end
                continue
        if c == '"':
            end = _string_end(src, i)
            _blank(buf, i, end)
            i = end
            continue
        if c == "'":
            end = _char_literal_end(src, i)
            if end is not None:
                _blank(buf, i, end)
                i = end
                continue
        i += 1
    return "".join(buf)


# --------------------------------------------------------------------------- #
# Small backward / forward helpers over masked text
# --------------------------------------------------------------------------- #
def _skip_ws_back(mask: str, i: int) -> int:
    while i > 0 and mask[i - 1].isspace():
        i -= 1
    return i


def _skip_ws_fwd(mask: str, i: int) -> int:
    n = len(mask)
    while i < n and mask[i].isspace():
        i += 1
    return i


def _match_back(mask: str, i: int, open_c: str, close_c: str) -> int:
    """Given the index just past a ``close_c``, return the matching ``open_c``."""
    depth = 0
    j = i - 1
    while j >= 0:
        if mask[j] == close_c:
            depth += 1
        elif mask[j] == open_c:
            depth -= 1
            if depth == 0:
                return j
        j -= 1
    return -1


def _match_fwd(mask: str, i: int, open_c: str, close_c: str) -> int:
    """Given the index of an ``open_c``, return the index of its matching close."""
    depth = 0
    n = len(mask)
    j = i
    while j < n:
        if mask[j] == open_c:
            depth += 1
        elif mask[j] == close_c:
            depth -= 1
            if depth == 0:
                return j
        j += 1
    return -1


def collect_attributes(mask: str, item_start: int) -> list[str]:
    """Return the ``#[...]`` attribute bodies directly above ``item_start``.

    Walks backwards over attributes and item modifiers (``pub``, ``async``,
    ``unsafe``, ``extern``, ...) and stops at the first other token.
    """
    attrs: list[str] = []
    i = item_start
    while True:
        i = _skip_ws_back(mask, i)
        if i == 0:
            break
        c = mask[i - 1]
        if c == "]":
            open_idx = _match_back(mask, i, "[", "]")
            if open_idx > 0 and mask[open_idx - 1] == "#":
                attrs.append(mask[open_idx + 1 : i - 1])
                i = open_idx - 1
                continue
            break
        if c == ")":
            open_idx = _match_back(mask, i, "(", ")")
            if open_idx == -1:
                break
            i = open_idx
            continue
        if c.isalnum() or c == "_":
            j = i
            while j > 0 and (mask[j - 1].isalnum() or mask[j - 1] == "_"):
                j -= 1
            if mask[j:i] in ITEM_MODIFIERS:
                i = j
                continue
            break
        break
    attrs.reverse()
    return attrs


def _attr_path(inner: str) -> str:
    """Return an attribute's path with any argument list and spacing removed."""
    return inner.split("(")[0].replace(" ", "").replace("\n", "")


def _is_test_attr(inner: str) -> bool:
    """True for ``#[test]`` and the common test-runner spellings."""
    return bool(TEST_ATTR_RE.search(_attr_path(inner)))


def _is_cfg_test(inner: str) -> bool:
    """True for ``cfg(test)`` or an ``all``/``any`` wrapper around it.

    ``cfg(not(test))`` gates the non-test build and is therefore not a test gate.
    """
    text = " ".join(inner.split())
    if not CFG_RE.match(text):
        return False
    return bool(BARE_TEST_RE.search(text)) and not re.match(r"^cfg\s*\(\s*not\b", text)


def _braced_ranges(mask: str, keyword_re: re.Pattern[str]) -> list[tuple[int, int]]:
    """Find ``keyword name { ... }`` (and ``macro_rules! name { ... }``) ranges."""
    ranges: list[tuple[int, int]] = []
    for m in keyword_re.finditer(mask):
        j = _skip_ws_fwd(mask, m.end())
        if keyword_re is MACRO_RULES_RE:
            if j >= len(mask) or mask[j] != "!":
                continue
            j = _skip_ws_fwd(mask, j + 1)
        ident = IDENT_RE.match(mask, j)
        if ident:
            j = _skip_ws_fwd(mask, ident.end())
        if j < len(mask) and mask[j] == "{":
            close = _match_fwd(mask, j, "{", "}")
            if close != -1:
                ranges.append((j, close))
    return ranges


def _in_ranges(pos: int, ranges: list[tuple[int, int]]) -> bool:
    return any(start < pos < end for start, end in ranges)


# --------------------------------------------------------------------------- #
# The Rust counter
# --------------------------------------------------------------------------- #
@dataclass
class Finding:
    """One counted ``fn`` item."""

    name: str
    is_test: bool


def count_rust(src: str) -> list[Finding]:
    """Return every visible ``fn`` item in ``src``, tagged test or not.

    Counted: free functions, inherent-impl and trait-impl methods, trait method
    declarations (``fn f(&self);``) and provided methods, extern-block
    declarations, and functions nested inside another function's body.
    Not counted: ``fn`` in a type position, closures, and ``fn`` items written
    inside a ``macro_rules!`` body.
    """
    mask = mask_rust(src)
    test_mod_ranges: list[tuple[int, int]] = []
    for m in MOD_RE.finditer(mask):
        j = _skip_ws_fwd(mask, m.end())
        ident = IDENT_RE.match(mask, j)
        if ident:
            j = _skip_ws_fwd(mask, ident.end())
        if j >= len(mask) or mask[j] != "{":
            continue
        if not any(_is_cfg_test(a) for a in collect_attributes(mask, m.start())):
            continue
        close = _match_fwd(mask, j, "{", "}")
        if close != -1:
            test_mod_ranges.append((j, close))

    macro_ranges = _braced_ranges(mask, MACRO_RULES_RE)
    file_is_test = bool(FILE_CFG_TEST_RE.search(mask))

    findings: list[Finding] = []
    for m in FN_RE.finditer(mask):
        name_match = IDENT_RE.match(mask, _skip_ws_fwd(mask, m.end()))
        if not name_match:
            continue  # ``fn(`` - a function-pointer type, not a declaration
        name = name_match.group(0)
        if name == "fn":
            continue
        if _in_ranges(m.start(), macro_ranges):
            continue  # an unexpanded token tree, not a visible declaration
        attrs = collect_attributes(mask, m.start())
        is_test = (
            file_is_test
            or _in_ranges(m.start(), test_mod_ranges)
            or any(_is_cfg_test(a) for a in attrs)
            or any(_is_test_attr(a) for a in attrs)
        )
        findings.append(Finding(name=name, is_test=is_test))
    return findings


# --------------------------------------------------------------------------- #
# File discovery and per-crate aggregation
# --------------------------------------------------------------------------- #
def is_generated_text(src: str) -> bool:
    """True when the file's first few lines carry a ``// @generated`` marker."""
    head = src.splitlines()[:GENERATED_HEADER_LINES]
    return any(GENERATED_MARKER_RE.search(line) for line in head)


def iter_rust_files(root: Path, skip_dirs: set[str]) -> list[Path]:
    """Return every ``.rs`` file under ``root`` (or ``root`` itself if a file).

    Dot-directories are always skipped: ``.git`` holds no source, and tool
    scratch such as ``.claude/worktrees`` is a second checkout of the same
    sources, so walking it would double the numbers for a repository-root scan.
    """
    if root.is_file():
        return [root] if root.suffix == ".rs" else []
    found: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(
            d for d in dirnames if not d.startswith(".") and d not in skip_dirs
        )
        for name in sorted(filenames):
            if name.endswith(".rs"):
                found.append(Path(dirpath) / name)
    return found


@dataclass
class CrateResult:
    """Per-file counts for one crate, plus its total."""

    name: str
    path: str
    files: list[tuple[str, int]] = field(default_factory=list)

    @property
    def total(self) -> int:
        return sum(count for _, count in self.files)


def scan_crate(
    name: str,
    root: Path,
    exclude_tests: bool,
    exclude_generated: bool,
) -> CrateResult:
    """Count the functions in every ``.rs`` file under one crate root."""
    skip_dirs = GENERATED_DIRS if exclude_generated else set()
    result = CrateResult(name=name, path=str(root))
    for path in iter_rust_files(root, skip_dirs):
        try:
            src = path.read_text(encoding="utf-8", errors="replace")
        except OSError as exc:
            print(f"warning: {path}: {exc}; skipped", file=sys.stderr)
            continue
        if exclude_generated and is_generated_text(src):
            continue
        findings = count_rust(src)
        kept = sum(1 for f in findings if not (exclude_tests and f.is_test))
        if path == root:
            shown = path.name
        else:
            try:
                shown = str(path.relative_to(root))
            except ValueError:
                shown = str(path)
        result.files.append((shown, kept))
    result.files.sort(key=lambda row: (-row[1], row[0]))
    return result


# --------------------------------------------------------------------------- #
# Reporting
# --------------------------------------------------------------------------- #
def print_table(crates: list[CrateResult], exclude_tests: bool) -> None:
    """Print a per-file / per-crate table plus the grand total."""
    for crate in crates:
        print(f"{crate.name}  ({crate.path})")
        if not crate.files:
            print("  (no .rs files)")
        width = max((len(name) for name, _ in crate.files), default=0)
        for name, count in crate.files:
            print(f"  {name:<{width}}  {count:>6}")
        print(f"  {'total':<{width}}  {crate.total:>6}")
        print()
    grand = sum(c.total for c in crates)
    files = sum(len(c.files) for c in crates)
    note = " (tests excluded)" if exclude_tests else ""
    print(f"grand total: {grand} function definition(s) in {files} file(s){note}")


def build_json(crates: list[CrateResult]) -> dict:
    """Build the machine-readable report."""
    return {
        "crates": [
            {
                "name": crate.name,
                "path": crate.path,
                "files": [{"file": name, "count": count} for name, count in crate.files],
                "total": crate.total,
            }
            for crate in crates
        ],
        "grand_total": sum(crate.total for crate in crates),
    }


# --------------------------------------------------------------------------- #
# Self-test: a built-in fixture that pins the counting rules
# --------------------------------------------------------------------------- #
SELF_TEST_FIXTURE = r'''
//! Crate docs: fn in_module_doc() {} must not count.

// line comment: fn in_line_comment() {}
/* block comment: fn in_block_comment() {}
   /* nested */ fn in_nested_comment() {} */
/// doc comment: fn in_doc_comment() {}
pub const DOC: &str = "fn in_string_literal() {}";
pub const RAW: &str = r#"fn in_raw_string() {}"#;
pub const RAW2: &str = r##"fn in_raw2() {}"##;
pub const BYTES: &[u8] = b"fn in_byte_string() {}";
pub const CH: char = 'f';

pub fn free_fn(a: u32) -> u32 { a + 1 }

pub fn generic_fn<T>(value: T) -> T
where
    T: Clone,
{
    value.clone()
}

pub const fn const_fn() -> usize { 8 }

pub async fn async_free() {}

struct Holder { v: usize }

impl Holder {
    pub fn new(v: usize) -> Self { Self { v } }
    pub fn with_closure(&self) -> usize {
        let add = |x: usize| x + 1;
        let get = move || self.v;
        add(get())
    }
    fn with_fn_ptr(&self, cb: fn(usize) -> usize) -> usize { cb(self.v) }
    pub(crate) async fn run(&self) -> usize { self.v }
}

pub trait Service {
    fn declared(&self) -> bool;
    fn provided(&self) -> u8 { 1 }
}

extern "C" {
    fn c_binding(x: i32) -> i32;
}

macro_rules! gen {
    ($n:ident) => { fn $n() -> u8 { 0 } };
}

macro_rules! stamped {
    () => { fn generated_in_macro() -> u8 { 1 } };
}

fn outer() -> u8 {
    fn nested_inner() -> u8 { 2 }
    nested_inner()
}

#[test]
fn test_plain() {}

#[tokio::test]
async fn test_async() {}

#[cfg(test)]
mod tests {
    fn helper_in_test_mod() -> u8 { 1 }
    mod deeper { fn deep_helper() {} }
}
'''

# Production definitions: free_fn, generic_fn, const_fn, async_free, new,
# with_closure, with_fn_ptr, run, declared, provided, c_binding, outer,
# nested_inner.
SELF_TEST_EXPECTED_ALL = 17
SELF_TEST_EXPECTED_PROD = 13
SELF_TEST_EXPECTED_TEST = 4
SELF_TEST_FORBIDDEN_NAMES = {
    "in_module_doc",
    "in_line_comment",
    "in_block_comment",
    "in_nested_comment",
    "in_doc_comment",
    "in_string_literal",
    "in_raw_string",
    "in_raw2",
    "in_byte_string",
    "generated_in_macro",
    "$n",
}


def run_self_test() -> int:
    """Check the counter against the built-in fixture; return an exit status."""
    findings = count_rust(SELF_TEST_FIXTURE)
    tests = sum(1 for f in findings if f.is_test)
    prod = len(findings) - tests
    failures: list[str] = []

    if len(findings) != SELF_TEST_EXPECTED_ALL:
        failures.append(
            f"expected {SELF_TEST_EXPECTED_ALL} definitions, got {len(findings)}: "
            f"{[(f.name, f.is_test) for f in findings]}"
        )
    if prod != SELF_TEST_EXPECTED_PROD:
        failures.append(
            f"expected {SELF_TEST_EXPECTED_PROD} non-test definitions, got {prod}: "
            f"{[f.name for f in findings if not f.is_test]}"
        )
    if tests != SELF_TEST_EXPECTED_TEST:
        failures.append(
            f"expected {SELF_TEST_EXPECTED_TEST} test definitions, got {tests}: "
            f"{[f.name for f in findings if f.is_test]}"
        )

    names = {f.name for f in findings}
    leaked = names & SELF_TEST_FORBIDDEN_NAMES
    if leaked:
        failures.append(f"false positives counted: {sorted(leaked)}")
    missing = {
        "free_fn",
        "generic_fn",
        "const_fn",
        "async_free",
        "new",
        "with_closure",
        "with_fn_ptr",
        "run",
        "declared",
        "provided",
        "c_binding",
        "outer",
        "nested_inner",
        "test_plain",
        "test_async",
        "helper_in_test_mod",
        "deep_helper",
    } - names
    if missing:
        failures.append(f"definitions not counted: {sorted(missing)}")

    if failures:
        for line in failures:
            print(f"FAIL: {line}", file=sys.stderr)
        return 1
    print(
        "count_functions.py self-test: OK "
        f"({len(findings)} definitions: {prod} production, {tests} test)"
    )
    return 0


# --------------------------------------------------------------------------- #
# CLI
# --------------------------------------------------------------------------- #
def parse_targets(
    tokens: list[str], pairs: list[list[str]]
) -> list[tuple[str, Path]]:
    """Turn positional tokens and ``--crate NAME PATH`` pairs into targets.

    A positional token is a plain path (whose crate name is its last path
    component) or a ``name=path`` / ``name:path`` pair.
    """
    targets: list[tuple[str, Path]] = []
    for token in tokens:
        name, path = split_target(token)
        targets.append((name, Path(path)))
    for name, path in pairs:
        targets.append((name, Path(path)))
    if not targets:
        raise SystemExit("error: give at least one path (or --crate NAME PATH)")
    return targets


def split_target(token: str) -> tuple[str, str]:
    """Split ``name=path`` / ``name:path`` into name and path, else derive a name."""
    for separator in ("=", ":"):
        if separator in token:
            name, _, path = token.partition(separator)
            if name and path and "/" not in name:
                return name, path
    path = token.rstrip("/")
    return (Path(path).name or path or "crate"), token


def normalise_crate_args(groups: list[list[str]]) -> list[tuple[str, str]]:
    """Normalise ``--crate`` arguments into ``(name, path)`` pairs.

    Each group from argparse holds ``[NAME, PATH]``: an explicit crate name and
    the directory (or file) to walk.  Positional targets carry their own
    ``name=path`` / ``name:path`` spelling; this flag is the two-token form.
    """
    return [(group[0], group[1]) for group in groups]


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="count_functions.py",
        description=(
            "Count Rust function definitions in one or more crate directories. "
            "Comments, strings and raw strings are masked out first, so a 'fn' "
            "written in prose or in a string is never counted."
        ),
        epilog=(
            "Examples:\n"
            "  tools/count_functions.py crates/codemason-config\n"
            "  tools/count_functions.py crates/codemason-config/src "
            "crates/codemason-types/src\n"
            "  tools/count_functions.py my-crate=crates/codemason-config/src --json\n"
            "  tools/count_functions.py . --exclude-tests --exclude-generated\n"
            "  tools/count_functions.py --self-test\n"
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "targets",
        nargs="*",
        metavar="PATH",
        help="a crate directory (or .rs file), or name=path / name:path",
    )
    parser.add_argument(
        "--crate",
        action="append",
        nargs=2,
        default=[],
        metavar=("NAME", "PATH"),
        help="a crate as NAME PATH (repeatable)",
    )
    parser.add_argument(
        "--exclude-tests",
        action="store_true",
        help="skip #[cfg(test)] modules and #[test] functions",
    )
    parser.add_argument(
        "--exclude-generated",
        action="store_true",
        help=(
            "skip files with a '// @generated' header and anything under "
            "target/, vendor/ or build/"
        ),
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="emit machine-readable JSON instead of a table",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="run the built-in fixture assertions and exit (non-zero on failure)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Entry point: run the self-test, or scan the given targets."""
    args = parse_args(argv)
    if args.self_test:
        return run_self_test()

    try:
        targets = parse_targets(args.targets, normalise_crate_args(args.crate))
    except SystemExit as exc:  # no targets given: a usage error, not a scan
        print(exc, file=sys.stderr)
        return 2

    crates: list[CrateResult] = []
    for name, path in targets:
        if not path.exists():
            print(f"error: {path}: no such file or directory", file=sys.stderr)
            return 2
        crates.append(scan_crate(name, path, args.exclude_tests, args.exclude_generated))

    if args.json:
        print(json.dumps(build_json(crates), indent=2))
    else:
        print_table(crates, args.exclude_tests)
    return 0


if __name__ == "__main__":
    sys.exit(main())
