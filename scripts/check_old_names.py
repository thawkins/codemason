#!/usr/bin/env python3
"""CI guard: no name that scheduled jobs replaced is left.

"Scheduled" replaced two older features and has no alias for them, so an old
name in the code or the documents names something that does not exist
(docs/superpowers/specs/2026-12-23-scheduled-jobs-design.md, "What is removed").

Reads the tracked files that `is_scanned` accepts and reports every line that
matches `OLD_NAME`. A line that must hold an old name, such as one of a test
that proves the name is gone, says why with `old-name-ok: <reason>`. A marker
without a reason does not count.

Usage: python3 scripts/check_old_names.py [--self-test]
Exit code: 0 = clean, 1 = an old name found or the self-test failed.
"""

from __future__ import annotations

import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

OLD_NAME = re.compile(
    r"(?<![aA])[Cc]ron(?!tab|ym)|CRON(?!YM)|[Aa]utomation|AUTOMATION|/auto/"
)
MARKER = re.compile(r"old-name-ok:[ \t]*[A-Za-z]")

DOCUMENTS = {"SPEC.md", "QUICKSTART.md", "GUI-QUICKSTART.md", "README.md"}
DOCUMENT_FOLDERS = ("docs/openapi/", "docs/howtos/")
CRATE_DOCS = re.compile(r"crates/[^/]+/DOCS\.md")

# The upgrade steps must name the tables and sessions they delete.
EXEMPT = {
    "crates/codemason-storage/src/storage.rs",
    "crates/codemason-storage/tests/test_scheduled_migration.rs",
}


def is_scanned(path: str) -> bool:
    """Whether the guard reads the tracked file `path`."""
    if path in EXEMPT:
        return False
    if path.startswith(DOCUMENT_FOLDERS):
        return not path.endswith(".pdf")
    if path in DOCUMENTS or CRATE_DOCS.fullmatch(path):
        return True
    is_source = path.endswith(".rs") or path.rsplit("/", 1)[-1] == "Cargo.toml"
    return is_source and not path.startswith("vendor/")


def old_names(text: str) -> list[tuple[int, str]]:
    """The lines of `text` with an old name, with their numbers."""
    return [
        (number, line.strip())
        for number, line in enumerate(text.splitlines(), 1)
        if OLD_NAME.search(line) and not MARKER.search(line)
    ]


def scan() -> int:
    """Checks the tracked files and prints each hit."""
    listed = subprocess.run(
        ["git", "ls-files", "-z"], cwd=ROOT, check=True, capture_output=True
    )
    paths = [p for p in listed.stdout.decode("utf-8").split("\0") if is_scanned(p)]
    if not paths:
        print("check-old-names: FAIL: found no file to read")
        return 1
    hits = 0
    for path in paths:
        # A tracked file can be gone from the working tree before a commit.
        if not (ROOT / path).is_file():
            continue
        text = (ROOT / path).read_text(encoding="utf-8", errors="replace")
        for number, line in old_names(text):
            print(f"{path}:{number}: {line[:120]}")
            hits += 1
    if hits:
        print(f"check-old-names: FAIL: {hits} line(s) with an old name.")
        print("Use the names of scheduled jobs. Only a line that must hold the old")
        print("name, as in a test that it is gone, takes 'old-name-ok: <reason>'.")
        return 1
    print(f"check-old-names: OK ({len(paths)} files)")
    return 0


def self_test() -> int:
    """Checks the rules on lines and paths with a known answer."""
    lines = {
        'let tool = "cron_add";': True,
        "struct CronPanel;": True,
        "const CRON_TICK: u64 = 30;": True,
        '"automation": {}': True,
        "Automation runs": True,
        "AUTOMATION_DIR": True,
        "POST /auto/nightly": True,
        "edit your crontab": False,
        "an acronym, or ACRONYM": False,
        "/scheduled/nightly/webhook": False,
        "/automatic and autofix": False,
        '"cron_add" // old-name-ok: proves that the tool is gone': False,
        '"cron_add" // old-name-ok:': True,
        '"cron_add" // old-name-ok:   ': True,
        '"cron_add", // old-name-ok: "': True,
    }
    paths = {
        "src/main.rs": True,
        "crates/codemason-gui/tests/all.rs": True,
        "crates/codemason-gui/Cargo.toml": True,
        "Cargo.toml": True,
        "crates/codemason-server/DOCS.md": True,
        "docs/howtos/config.md": True,
        "docs/openapi/openapi.json": True,
        "SPEC.md": True,
        "docs/howtos/pdf/config.pdf": False,
        "CHANGELOG.md": False,
        "docs/superpowers/specs/x.md": False,
        "vendor/x/src/lib.rs": False,
        "crates/codemason-storage/src/storage.rs": False,
        "crates/codemason-storage/src/storage/scheduled.rs": True,
    }
    wrong = [line for line, hit in lines.items() if bool(old_names(line)) != hit]
    wrong += [path for path, read in paths.items() if is_scanned(path) != read]
    if old_names("fine\nlet cron = 1;\n") != [(2, "let cron = 1;")]:
        wrong.append("the line number")
    for case in wrong:
        print(f"check-old-names: self-test FAIL: {case}")
    if wrong:
        return 1
    print("check-old-names: self-test OK")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    if sys.argv[1:]:
        print(f"check-old-names: unknown argument: {' '.join(sys.argv[1:])}")
        sys.exit(1)
    sys.exit(scan())
