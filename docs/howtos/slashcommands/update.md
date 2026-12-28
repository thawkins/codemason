# /update

> Check for a newer release on GitHub

## Overview

`/update` checks the codemason GitHub releases for a newer version. The check
runs in the background: a "Checking for updates..." line appears first, and the
result follows in the transcript.

`/update install` is meant to download the release and replace the running
binary, but **it does not install anything yet**. It does not recognise the file
names of the releases, so it reports that there is no binary for your platform.
Download the new version from the
[releases page](https://github.com/thawkins/codemason/releases) instead.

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
| `install` | Does not install yet; links to the releases page when there is a newer release |
| `help` | Show the forms of the command |

Any other word shows the usage.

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
[warn]  Update v1.0.197 found but no binary available for this platform.

Visit https://github.com/thawkins/codemason/releases to download manually.
```

## Limits

- A check that fails, for example without a network connection, also says that
  codemason is up to date. The reason is only in the debug log.
- A downloaded binary is only accepted when its SHA-256 digest matches (SEC-043).
  `install` does not read the digest of the release yet; it only takes one from the
  `CODEMASON_UPDATE_SHA256` environment variable.

## Related

- `/doctor`  -  makes the same check as part of its report
- [Releases](https://github.com/thawkins/codemason/releases)  -  manual downloads
