#!/usr/bin/env bash
#
# cargo_clean.sh - reclaim disk space used by Rust build artifacts.
#
# Walks every directory under the projects root (default ~/Projects) and
# finds each one whose root holds a Cargo.toml. `cargo clean` then runs in
# every such directory, except a crate that belongs to a workspace under
# the same root: cleaning the workspace root already removes its build
# artifacts, so running there again would only repeat the work. Build
# output (target), dependency trees (node_modules) and hidden directories
# (.git and friends) are never descended into, and nothing outside the
# projects root is touched.
#
# Usage:
#   scripts/cargo_clean.sh            # clean every Rust project found
#   scripts/cargo_clean.sh -n         # dry run: list what would be cleaned
#   scripts/cargo_clean.sh -y         # do not prompt for confirmation
#   scripts/cargo_clean.sh -d DIR     # use DIR as the projects root
#   scripts/cargo_clean.sh -h         # show this help
#
# Exit status: 0 on success, 1 if any project's cargo clean failed.

set -uo pipefail

PROJECTS_ROOT="${HOME}/Projects"
DRY_RUN=0
ASSUME_YES=0

usage() {
    sed -n '3,22p' "$0" | sed 's/^# \{0,1\}//'
}

while getopts ':nyd:h' opt; do
    case "$opt" in
        n) DRY_RUN=1 ;;
        y) ASSUME_YES=1 ;;
        d) PROJECTS_ROOT="$OPTARG" ;;
        h) usage; exit 0 ;;
        :) echo "error: -${OPTARG} requires an argument" >&2; exit 2 ;;
        *) echo "error: unknown option -${OPTARG}" >&2; usage >&2; exit 2 ;;
    esac
done
shift $((OPTIND - 1))

PROJECTS_ROOT="${PROJECTS_ROOT%/}"

if [ ! -d "$PROJECTS_ROOT" ]; then
    echo "error: projects root not found: $PROJECTS_ROOT" >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo not found on PATH" >&2
    exit 1
fi

# A manifest declares a workspace when it holds a [workspace] table.
is_workspace_manifest() {
    grep -qE '^[[:space:]]*\[workspace\]' "$1" 2>/dev/null
}

# Every directory under the projects root holding a Cargo.toml, in path
# order, without descending into build output, dependency trees or hidden
# directories.
manifests=()
while IFS= read -r manifest; do
    manifests+=("$(dirname "$manifest")")
done < <(find "$PROJECTS_ROOT" \
            \( -name target -o -name node_modules -o -name '.*' \) -prune -o \
            -name Cargo.toml -type f -print 2>/dev/null | sort)

# Drop any crate whose ancestor under the same root is a workspace: the
# workspace root's own cargo clean covers it.
projects=()
skipped=0
covering=()
for dir in "${manifests[@]}"; do
    covered=0
    ancestor="$(dirname "$dir")"
    while [ "$ancestor" != "$PROJECTS_ROOT" ] && [ "$ancestor" != "/" ] && [ "$ancestor" != "." ]; do
        if [ -f "$ancestor/Cargo.toml" ] && is_workspace_manifest "$ancestor/Cargo.toml"; then
            covered=1
            break
        fi
        ancestor="$(dirname "$ancestor")"
    done
    if [ "$covered" -eq 1 ]; then
        skipped=$((skipped + 1))
        covering+=("$ancestor")
    else
        projects+=("$dir")
    fi
done

if [ ${#projects[@]} -eq 0 ]; then
    echo "No Rust projects (Cargo.toml) found under $PROJECTS_ROOT"
    exit 0
fi

echo "Projects root: $PROJECTS_ROOT"
echo "Found ${#projects[@]} Rust project(s):"
for dir in "${projects[@]}"; do
    size=$(du -sh "$dir/target" 2>/dev/null | cut -f1)
    printf '  %-60s target: %s\n' "${dir#"$PROJECTS_ROOT"/}" "${size:-none}"
done
echo

if [ "$skipped" -ne 0 ]; then
    echo "Skipped $skipped workspace member(s), covered by these workspace roots:"
    printf '%s\n' "${covering[@]}" | sort -u | while IFS= read -r root; do
        printf '  %s\n' "${root#"$PROJECTS_ROOT"/}"
    done
    echo
fi

if [ "$DRY_RUN" -eq 1 ]; then
    echo "Dry run - nothing cleaned."
    exit 0
fi

if [ "$ASSUME_YES" -eq 0 ]; then
    read -r -p "Run 'cargo clean' in all of them? [y/N] " reply
    case "$reply" in
        [yY]|[yY][eE][sS]) ;;
        *) echo "Aborted."; exit 0 ;;
    esac
fi

failed=0
for dir in "${projects[@]}"; do
    name="${dir#"$PROJECTS_ROOT"/}"
    printf 'Cleaning %s ... ' "$name"
    if ( cd "$dir" && cargo clean >/dev/null 2>&1 ); then
        echo "ok"
    else
        echo "FAILED"
        failed=$((failed + 1))
    fi
done

echo
if [ "$failed" -ne 0 ]; then
    echo "Done with $failed failure(s)."
    exit 1
fi
echo "Done."
exit 0
