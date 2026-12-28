# /update

> Check for a newer release on GitHub and install it

## Overview

`/update` checks the codemason GitHub releases for a newer version. The check
runs in the background: a "Checking for updates..." line appears first, and the
result follows in the transcript.

`/update install` downloads the binary of the newer release, checks it against
the SHA-256 digest that the release publishes, and replaces the running program.
Restart codemason to use the new version.

## Syntax

```
/update
/update install
/update help
```

## Options / Subcommands

| Form | Description |
|------|-------------|
| (bare) | Check for a newer release; print the version and release notes |
| `install` | Download the newer release and replace the running binary |
| `help` | Show the usage table |

Any other word prints `[warn] Unknown subcommand` with the usage and starts no
check.

## Examples

A newer release is available:

```
From: /update
[search] Checking for updates...
[new] Update available: v1.0.197

<first 500 characters of the release notes>

Run `/update install` to install.
```

You have the latest release:

```
From: /update
[search] Checking for updates...
[ok] codemason is up to date (v1.0.196).
```

`install` with a newer release:

```
From: /update install
v Downloading latest release...
[ok] Updated to v1.0.197! Please restart codemason to use the new version.
```

A check that failed:

```
From: /update
[search] Checking for updates...
[warn] Could not check for updates: GitHub API returned 403 Forbidden
```

## Limits

- Releases have a binary for Linux x86_64, macOS arm64 and Windows x86_64. On other
  platforms `install` links to the releases page.
- The download is several hundred MB.
- The folder of the program must be writable. If you installed the `.deb`, `.rpm`,
  `.pkg` or `.msi` package, install the new package instead.
- A download without a digest, or with another one, is refused, and your program stays
  as it is (SEC-043). For a release without a digest, you can give the expected one in
  the `CODEMASON_UPDATE_SHA256` environment variable.
- On Windows the old program stays next to the new one as `cdmn.old` until the next
  update.

## Related

- `/doctor`  -  makes the same check as part of its report
- [Releases](https://github.com/thawkins/codemason/releases)  -  manual downloads
