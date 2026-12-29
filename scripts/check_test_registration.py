#!/usr/bin/env python3
"""CI guard: reject test files that no test target compiles.

Every crate sets ``autotests = false`` and builds one ``tests/all.rs`` binary, so
a new ``tests/test_x.rs`` runs only once a ``mod`` declaration reaches it. Cargo
says nothing about a file that is left out: its tests just never run.

The scanner follows ``mod x;`` and ``#[path = ".."] mod x;`` from ``tests/all.rs``
and from every source file (for the ``#[cfg(test)] #[path]`` hooks), then reports
each file under ``tests/`` that holds a test function but was not reached.

Scope: ``crates/*/tests/**/*.rs`` and the root ``tests/**/*.rs``.

Usage:
    python3 scripts/check_test_registration.py
    python3 scripts/check_test_registration.py --self-test

Exit code: 0 = clean, 1 = at least one test file is never compiled.
"""

from __future__ import annotations

import pathlib
import re
import sys
import tempfile

TEST_FN = re.compile(r"^\s*#\[(?:\w+::)*test\b", re.M)
# Attributes, then `mod name;`. Anchored to the start of a line, so a
# commented-out declaration does not count.
MOD_DECL = re.compile(
    r"^[ \t]*(?P<attrs>(?:#\[[^\n]*?\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*;",
    re.M,
)
PATH_ATTR = re.compile(r'#\[path\s*=\s*"([^"]+)"\]')


def children(path: pathlib.Path) -> list[pathlib.Path]:
    """Return the existing files that the ``mod`` declarations in ``path`` name."""
    found = []
    for decl in MOD_DECL.finditer(path.read_text(encoding="utf-8", errors="replace")):
        name = decl["name"]
        if hook := PATH_ATTR.search(decl["attrs"]):
            options = [path.parent / hook[1]]
        else:
            # Next to a root or #[path]-loaded file, else in the module's folder.
            folders = [path.parent, path.parent / path.stem]
            options = [f / tail for f in folders for tail in (f"{name}.rs", f"{name}/mod.rs")]
        found.extend(option.resolve() for option in options if option.is_file())
    return found


def unregistered(crate: pathlib.Path) -> list[pathlib.Path]:
    """Return the test files of ``crate`` that no declaration reaches."""
    tests = crate / "tests"
    queue = [p.resolve() for p in (crate / "src").rglob("*.rs")]
    if (tests / "all.rs").is_file():
        queue.append((tests / "all.rs").resolve())
    reached = set(queue)
    while queue:
        for child in children(queue.pop()):
            if child not in reached:
                reached.add(child)
                queue.append(child)
    return [
        path
        for path in sorted(tests.rglob("*.rs"))
        if path.resolve() not in reached
        and TEST_FN.search(path.read_text(encoding="utf-8", errors="replace"))
    ]


def self_test() -> int:
    """Check a throwaway crate: only its unreachable test files may be reported."""
    test = "#[test]\nfn works() {}\n"
    files = {
        "src/lib.rs": '#[cfg(test)]\n#[path = "../tests/inline/hook.rs"]\nmod hook;\n',
        "tests/all.rs": '#[path = "test_ok.rs"]\nmod test_ok;\n'
        '// #[path = "test_commented.rs"] mod test_commented;\n',
        "tests/test_ok.rs": "mod nested;\n" + test,
        "tests/nested.rs": test,
        "tests/inline/hook.rs": test,
        "tests/support.rs": "pub fn helper() {}\n",
        "tests/test_commented.rs": test,
        "tests/test_missing.rs": "#[tokio::test]\nasync fn works() {}\n",
    }
    with tempfile.TemporaryDirectory() as folder:
        crate = pathlib.Path(folder)
        for name, text in files.items():
            (crate / name).parent.mkdir(parents=True, exist_ok=True)
            (crate / name).write_text(text, encoding="utf-8")
        found = [path.name for path in unregistered(crate)]
    if found != ["test_commented.rs", "test_missing.rs"]:
        print(f"ERROR: self-test failed - reported {found}", file=sys.stderr)
        return 1
    print("OK: self-test - unregistered test files fail the guard, registered ones pass.")
    return 0


def main() -> int:
    if "--self-test" in sys.argv:
        return self_test()
    crates = [*sorted(pathlib.Path("crates").iterdir()), pathlib.Path(".")]
    offenders = [path for crate in crates for path in unregistered(crate)]
    if offenders:
        print(f"ERROR: {len(offenders)} test file(s) are never compiled, so never run:")
        for path in offenders:
            print(f"  {path}")
        print('Add `#[path = "<file>"] mod <name>;` to the tests/all.rs of the crate.')
        return 1
    print("OK: every test file is reached from a test target.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
