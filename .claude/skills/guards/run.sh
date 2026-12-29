#!/usr/bin/env bash
# Run every fast check, then clippy, the dead-code lint and rustdoc on the crates
# this branch changed.
# Usage: bash .claude/skills/guards/run.sh [--no-clippy]
#   --no-clippy  skip all three compiler checks
set -u
cd "$(git rev-parse --show-toplevel)" || exit 1

mkdir -p target/temp
logs=$(mktemp -d target/temp/guards.XXXXXX) || exit 1
trap 'rm -rf "$logs"' EXIT

failed=()
names=()
pids=()
# start <name> <command...>: run one check in the background.
start() {
    "${@:2}" >"$logs/${#names[@]}" 2>&1 &
    names+=("$1")
    pids+=($!)
}
# finish: wait for every started check and report in order.
finish() {
    local i
    for i in "${!names[@]}"; do
        if wait "${pids[$i]}"; then
            echo "PASS  ${names[$i]}"
        else
            echo "FAIL  ${names[$i]}"
            tail -40 "$logs/$i"
            failed+=("${names[$i]}")
        fi
    done
    names=()
    pids=()
}

# The guards only read the sources, so they are safe to run side by side.
start "cargo fmt" cargo fmt --all -- --check
for script in scripts/check-*.sh; do
    start "$(basename "$script")" bash "$script"
done
start "check-doc-links.py" python3 scripts/check-doc-links.py
finish

base=$(git merge-base HEAD origin/main) || {
    echo "FAIL  origin/main is missing: run 'git fetch origin main'"
    exit 1
}
# Committed, uncommitted and untracked changes.
changed=$({ git diff --name-only "$base"; git ls-files --others --exclude-standard; } | sort -u)

if grep -qE '^(Cargo\.(toml|lock)|rust-toolchain\.toml|\.cargo/.*|vendor/.*)$' <<<"$changed"; then
    scope=(--workspace)
else
    scope=()
    for crate in $(sed -nE 's#^crates/([^/]+)/.*(\.rs|Cargo\.toml)$#\1#p' <<<"$changed" | sort -u); do
        [ -f "crates/$crate/Cargo.toml" ] && scope+=(-p "$crate")
    done
    grep -qE '^(src/.*\.rs|tests/.*\.rs|build\.rs)$' <<<"$changed" && scope+=(-p codemason)
fi

if [ "${1:-}" = "--no-clippy" ]; then
    echo "SKIP  clippy, dead code, rustdoc (--no-clippy)"
elif [ ${#scope[@]} -eq 0 ]; then
    echo "SKIP  clippy, dead code, rustdoc (no Rust changes)"
else
    # Same flags as .github/workflows/ci.yml.
    start "clippy ${scope[*]}" cargo clippy "${scope[@]}" --all-targets -- -D warnings \
        -A clippy::used_underscore_items -A clippy::redundant_pub_crate \
        -A clippy::wildcard_imports
    # The root package has no library, and cargo refuses --lib for it alone.
    lib_scope=()
    for arg in "${scope[@]}"; do
        case "$arg" in
            -p | codemason) ;;
            --workspace) lib_scope+=("$arg") ;;
            *) lib_scope+=(-p "$arg") ;;
        esac
    done
    # Cargo's lock on target/ makes these wait for each other, so they do not
    # compile at the same time.
    if [ ${#lib_scope[@]} -gt 0 ]; then
        start "dead code ${lib_scope[*]}" \
            env RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports' \
            cargo check "${lib_scope[@]}" --lib --all-features
    fi
    start "rustdoc ${scope[*]}" env RUSTDOCFLAGS='-D warnings' cargo doc "${scope[@]}" --no-deps
    finish
fi

if [ ${#failed[@]} -gt 0 ]; then
    printf '\n%d check(s) failed: %s\n' "${#failed[@]}" "$(IFS=,; echo "${failed[*]}")"
    exit 1
fi
printf '\nAll checks passed.\n'
