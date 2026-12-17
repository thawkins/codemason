# /github

> GitHub integration: /github login | logout | status | help

## Overview

`/github` manages GitHub authentication for the GUI session.

Token sources (highest priority first):

- The `GITHUB_TOKEN` environment variable
- The stored token file `~/.codemason/github_token`
- The authenticated `gh` CLI (`gh auth token`), used as a fallback

`/github login` runs the OAuth device flow. codemason reuses the OAuth
application the Copilot provider registers, so the token `/github login`
stores is a GitHub App token (`ghu_`) without repository-administration
permission: it can read issues, PRs, and repositories, but it cannot create a
repository (`POST /user/repos` answers `403 Resource not accessible by
integration`). When the stored token is such an app token and `gh` is
authenticated, the GitHub tools and the `/new --github` scaffolder use the
CLI credential instead. Set `CODEMASON_GITHUB_NO_GH_CLI=1` to disable the
fallback.

## Syntax

```
/github
/github login
/github logout
/github status
/github help
```

## Options

| Form | Description |
| ---- | ----------- |
| `/github` | bare form, no subcommand |
| `/github login` | start the OAuth device flow |
| `/github logout` | remove stored credentials |
| `/github status` | report the current auth state |
| `/github help` | print command help |

## The login device flow

1. The command shows a user code in the message window.
2. A pending dialog opens.
3. The flow polls in the background until authorisation completes or the
   attempt times out.
4. On timeout the dialog reports:

```
Device flow timed out - please try /github login again.
```

`logout` removes stored credentials. `status` reports the current auth
state.

## Examples

Bare form:

```
/github
```

Start the device flow:

```
/github login
```

Check the auth state:

```
/github status
```

Remove stored credentials:

```
/github logout
```

## Output

- `login` shows the user code and opens the pending dialog; completion and
  failure arrive via the dialog.
- `status` prints whether a token is loaded.

## Notes

- The stored token lives in `~/.codemason/github_token`; `logout` removes
  stored credentials.
- `/spec reverse` fetches repos through the GitHub API.
- A pull request the agent opens with `gh pr create` in a **Bash** call is
  bound to the session, exactly as `github_create_pr` and `autofix_add` are, so
  the session's `PR/MRs` submenu, its sidebar count and Auto-fix all see it.
  The binding reads the request URL from the call's output and its title and
  head branch from that command's own `--title`/`-t` and `--head`/`-H`
  arguments. Only a call that exited `0` binds, and only when `gh pr create` is
  the program of a simple command, so `echo gh pr create <url>` and a `#`
  comment do not.

## Related

- `/gitlab` - the GitLab counterpart
- `/review` - reviews a GitHub pull request, and the switch and model for that
  feature
- `/spec reverse` - uses the GitHub API