# Design: permission rules judge the file, not its spelling

Status: approved by the owner on 2026-12-30. Built inline, one fresh review at the end.

## Problem

A rule such as `deny secrets/**` is compared with the text the model wrote. These get past it:
`./secrets/x`, `docs/../secrets/x`, the absolute path, a symlink, `move_file` and `copy_file` out of
the folder, `Edit` with both `path` and `file_path`, and `diff_files`.

## Approaches

| Approach | Trade-off |
| --- | --- |
| **Resolve the path before the check (chosen)** | One place for all rules. Costs a few system calls per file |
| Refuse paths with `..` or a leading `./` | Simple, but refuses honest calls, and misses symlinks and absolute paths |
| Add patterns for each spelling to every rule | No new code in the check, but a symlink cannot be written as a pattern |

## Decisions

1. A path is judged at two places: where its name points (`..` removed) and where it really is
   (symlinks followed as the system does). The stricter answer counts.
2. At each place a rule matches by the path relative to the working folder. A pattern that starts
   with `./`, `../` or the root matches too; one such as `**/docs/**` does not match by where the
   project is. In a project in a system folder, such as `/etc`, the built-in denylist does not
   count for its own files. A folder that exists also matches with a `/` at its end, so `secrets/**` covers `secrets`.
3. Every file of a call is judged. The source of `copy_file` and both files of `diff_files` are judged
   as reads, as the pictures of `pdf_write`; the source of `move_file` as a write.
4. The same holds for the general rules, the rules of an agent, the `dirs` lists and the seeds of a
   team blueprint. An "Always" answer is stored for the resolved path.

## Limits, stated in permissions.md

- A search with `Grep` or `Glob` from a folder above a denied one still finds files in it.
- Moving a folder above a denied one is not refused.
- An absolute pattern through a symlink does not match the real path.
- A `Bash` command is judged by its program name only.
