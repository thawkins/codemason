---
name: push-remote
description: Use when the user asks to push to remote or to push a release to remote.
argument-hint: "[release]"
disable-model-invocation: true
---

# Push to remote

Mode: `$ARGUMENTS`. `release` means a release push; empty means a normal push.
The rules are in `AGENTS.md`, "GitHub Access" and "Changelog Management".

1. **Check the branch.** Run `git status`, `git log origin/main..HEAD` and
   `git diff origin/main...HEAD --stat`. On `main`, stop and ask for a branch
   name: work reaches `main` only through a pull request.
2. **Release only: set the version.** Raise the patch number of `version` under
   `[workspace.package]` in `Cargo.toml`, unless the user gave a version. Run
   `cargo check --workspace` so cargo updates `Cargo.lock`.
3. **Update the documents** from the changes found in step 1:
   - `CHANGELOG.md`: entries under `[Unreleased]`, in Keep a Changelog format.
     For a release, move them under the new version and today's date.
   - `STATS.md`: the figures that changed, and the version for a release.
   - `SPEC.md`, `README.md`, `QUICKSTART.md`: whatever the changes made untrue
     or left out. Leave a file alone if nothing in it is affected.
4. **Verify.** Run `bash .claude/skills/guards/run.sh` and fix any failure.
5. **Commit.** Check `git status` for secrets and stray files, then stage the
   intended files by name. A normal commit message states what changed and why. A
   release commit message is exactly `Version: <version>` as its subject.
6. **Push** with `git push -u origin <branch>`. If it is rejected, fetch and
   merge the remote branch. Never force-push.
7. **Report** the branch, the commit and which documents changed.

Do not create a tag or a pull request unless the user asks for one.
