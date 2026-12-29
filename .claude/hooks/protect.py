#!/usr/bin/env python3
"""PreToolUse hook: block edits and commands this project forbids.

* Direct edits to Cargo.lock (cargo owns it) and to .env files (secrets).
* `git checkout` used to rewind files (AGENTS.md, "GitHub Access"). Switching
  or creating branches is still allowed.
* Costly or forbidden test and PR commands (AGENTS-LANGUAGE.md, "Test Commands";
  AGENTS.md, "GitHub Access"): `cargo test` other than `--doc` or `--test all`,
  a full `cargo nextest run` whose output is not saved to a file, and
  `gh pr checks --watch`.

Exit 2 blocks the call and shows stderr to Claude. This is a guard against
mistakes, not a security boundary: a command it cannot parse is allowed.
"""

import json
import os
import re
import shlex
import subprocess
import sys

SEPARATORS = {";", "&", "&&", "|", "||", "|&", "(", ")", "\n"}
GIT_VALUE_OPTIONS = {"-C", "-c", "--git-dir", "--work-tree", "--namespace"}
BRANCH_OPTIONS = {"-b", "-B", "--orphan", "-t", "--track", "--detach", "-d"}
# Resolving a merge conflict picks a side; it does not rewind work.
CONFLICT_OPTIONS = {"--ours", "--theirs"}
REWIND_OPTIONS = {"-f", "--force", "-p", "--patch"}
# Programs that run the command given as their arguments.
WRAPPERS = {"timeout", "time", "nice", "env", "command", "do", "then", "else", "!"}
# `cargo nextest run` options that select tests, and those that take a value (so
# that the value is not taken for a test-name filter).
SELECT_OPTIONS = ("-p", "--package", "-E", "--filterset", "--filter-expr")
NEXTEST_VALUE_OPTIONS = {
    "-j", "--jobs", "--test-threads", "--build-jobs", "-P", "--profile", "-F", "--features",
    "--cargo-profile", "--target", "--target-dir", "--manifest-path", "--config-file",
    "--config", "--retries", "--failure-output", "--success-output", "--status-level",
    "--final-status-level", "--partition", "--color", "--max-fail", "--run-ignored",
    "--no-tests", "--message-format", "--exclude", "--test", "--bin", "--bench", "--example",
}
# Output sent to a file: `> file`, `2> file`, `&> file` or `| tee file`.
SAVES_OUTPUT = re.compile(r">\s*(?!/dev/null)[^\s>&|]|\btee\s+\S")


def block(message):
    print(message, file=sys.stderr)
    sys.exit(2)


def check_file(path):
    name = os.path.basename(path)
    if name == "Cargo.lock":
        block("Blocked: do not edit Cargo.lock by hand. Change Cargo.toml and run cargo.")
    if name == ".env" or (name.startswith(".env.") and name != ".env.example"):
        block(f"Blocked: {name} may hold secrets. Ask the user to edit it.")


def split_commands(command):
    """Yield each simple command as a list of words."""
    # A heredoc body is data (often a commit message), not commands.
    command = re.sub(
        r"<<-?\s*(['\"]?)(\w+)\1([^\n]*)\n.*?^\s*\2[ \t]*$",
        r"\3",
        command,
        flags=re.S | re.M,
    )
    command = command.replace("\\\n", " ")
    lexer = shlex.shlex(command, posix=True, punctuation_chars=";&|()\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    lexer.commenters = ""
    words = []
    for token in lexer:
        if token in SEPARATORS or not token.strip(";&|()\n"):
            if words:
                yield words
            words = []
        else:
            words.append(token)
    if words:
        yield words


def drop_redirects(words):
    """Remove shell redirections, which are not arguments of the command."""
    kept, skip = [], False
    for word in words:
        if skip:
            skip = False
        elif match := re.match(r"\d*(?:<>|>>|>\||<|>)", word):
            skip = match.end() == len(word)  # the target is the next word
        else:
            kept.append(word)
    return kept


def git_output(cwd, *args):
    """Run git and return its stdout, or an empty string on failure."""
    result = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, timeout=5, check=False
    )
    return result.stdout.strip() if result.returncode == 0 else ""


def rewinds_files(args, cwd):
    """Return True if `git checkout <args>` would overwrite working files."""
    if "--" in args:
        return args[-1] != "--"
    options = {a.split("=")[0] for a in args if a.startswith("-") and a != "-"}
    if options & REWIND_OPTIONS or "--pathspec-from-file" in options:
        return True
    if options & (BRANCH_OPTIONS | CONFLICT_OPTIONS):
        return False
    names = [a for a in args if a == "-" or not a.startswith("-")]
    if len(names) > 1:
        return True  # git checkout <tree-ish> <path>
    if not names or names[0] == "-":
        return False
    if git_output(cwd, "rev-parse", "--verify", "--quiet", names[0] + "^{commit}"):
        return False
    # ls-files also matches directories, globs and tracked files since deleted.
    return bool(git_output(cwd, "ls-files", "--", names[0]))


def unwrap(words):
    """Drop leading variable assignments and wrappers such as `timeout 1500`."""
    while words:
        if re.match(r"\w+=", words[0]):
            words = words[1:]
        elif words[0] in WRAPPERS:
            words = words[1:]
            while words and re.match(r"-|\d", words[0]):
                words = words[1:]
        else:
            break
    return words


def runs_full_suite(args):
    """Return True if `cargo nextest run <args>` selects no crate and no test."""
    if "--no-run" in args:
        return False
    skip = False
    for arg in args:
        if skip:
            skip = False
        elif arg == "--":
            return True  # what follows goes to the test binaries
        elif arg.startswith(SELECT_OPTIONS) or not arg.startswith("-"):
            return False
        else:
            skip = arg in NEXTEST_VALUE_OPTIONS
    return True


def check_cargo(args, command):
    if args and args[0].startswith("+"):
        args = args[1:]
    if args[:1] in (["test"], ["t"]):
        one_target = "--test=all" in args or ("--test", "all") in zip(args, args[1:])
        if "--doc" not in args and not one_target:
            block(
                "Blocked: this workspace runs tests with `cargo nextest run`. Use "
                "`cargo nextest run -p <crate> -E 'test(test_<file>::)'`. Only "
                "`cargo test --doc` and `cargo test --test all` are allowed."
            )
    elif args[:1] == ["nextest"] and args[1:2] in (["run"], ["r"]):
        if runs_full_suite(args[2:]) and not SAVES_OUTPUT.search(command):
            block(
                "Blocked: the full suite can take 40 minutes, so save its output: add "
                "`> target/temp/<name>.log 2>&1`. To run less, use -p <crate> or -E."
            )


def check_command(command, cwd):
    for words in map(unwrap, map(drop_redirects, split_commands(command))):
        if not words:
            continue
        if words[0] == "cd" and len(words) > 1:
            target = os.path.join(cwd, os.path.expanduser(words[1]))
            cwd = target if os.path.isdir(target) else cwd
        program = os.path.basename(words[0])
        if program == "cargo":
            check_cargo(words[1:], command)
        elif program == "gh" and words[1:3] == ["pr", "checks"] and "--watch" in words:
            block(
                "Blocked: AGENTS.md forbids polling a pull request. Enable Auto-fix on it "
                "instead, or run `gh pr checks` once without --watch."
            )
        if program != "git":
            continue
        rest, git_cwd = words[1:], cwd
        while rest and rest[0].startswith("-"):
            if rest[0] == "-C" and len(rest) > 1:
                git_cwd = os.path.join(git_cwd, rest[1])
            rest = rest[2:] if rest[0] in GIT_VALUE_OPTIONS else rest[1:]
        if rest and rest[0] == "checkout" and rewinds_files(rest[1:], git_cwd):
            block(
                "Blocked: AGENTS.md forbids `git checkout` to rewind files because it "
                "loses work. Undo your own change with an edit, or ask the user."
            )


def main():
    event = json.load(sys.stdin)
    tool_input = event.get("tool_input", {})
    if event.get("tool_name") == "Bash":
        try:
            check_command(tool_input.get("command", ""), event.get("cwd") or os.getcwd())
        except (ValueError, OSError, subprocess.SubprocessError):
            return
    else:
        check_file(tool_input.get("file_path", ""))


if __name__ == "__main__":
    main()
