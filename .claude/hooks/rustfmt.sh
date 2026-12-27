#!/usr/bin/env bash
# PostToolUse hook: format each .rs file Claude edits (AGENTS-LANGUAGE.md,
# "MANDATORY: Run cargo fmt"). Runs rustfmt on the one file because a full
# `cargo fmt` over the workspace on every edit is needlessly slow.
# Exit 2 sends rustfmt's error back to Claude; the edit itself is kept.
set -u

file=$(jq -r '.tool_input.file_path // empty')
root=${CLAUDE_PROJECT_DIR:-$(pwd)}

case "$file" in
    # Vendored sources keep their upstream layout so patches stay reviewable.
    "$root"/vendor/*) exit 0 ;;
    "$root"/*.rs) ;;
    *) exit 0 ;;
esac
[ -f "$file" ] || exit 0

# rustfmt.toml supplies the edition and style.
if ! output=$(cd "$root" && rustfmt "$file" 2>&1); then
    printf 'rustfmt failed on %s:\n%s\n' "$file" "$output" >&2
    exit 2
fi
