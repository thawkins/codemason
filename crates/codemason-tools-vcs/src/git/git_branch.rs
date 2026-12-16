//! `git_branch` - List branches.

use anyhow::Result;
use serde_json::{Value, json};

use crate::{Tool, ToolContext, ToolOutput};

/// Tool that lists branches.
pub struct GitBranchTool;

#[async_trait::async_trait]
impl Tool for GitBranchTool {
    fn name(&self) -> &'static str {
        "git_branch"
    }

    fn description(&self) -> &'static str {
        "List local and remote git branches for the current repository, including the currently checked-out branch. \
         No required parameters. Set 'all' (boolean) to include remote-tracking branches (default true). \
         Use 'format' (enum 'short' or 'verbose') to show terse names or verbose output with upstream tracking info. \
         Common gotcha: branch detection relies on the repository having a valid git worktree; non-git directories will fail."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "all": {
                    "type": "boolean",
                    "description": "Include remote branches (default: true)"
                },
                "format": {
                    "type": "string",
                    "enum": ["short", "verbose"],
                    "description": "Output format: 'short' or 'verbose' with tracking info (default: short)"
                }
            }
        })
    }

    fn permission_category(&self) -> &'static str {
        "git:read"
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let all = input["all"].as_bool().unwrap_or(true);
        let format = input["format"].as_str().unwrap_or("short");
        let verbose = format == "verbose";

        let mut args = vec!["branch"];
        if verbose {
            args.push("-vv");
        }
        if all {
            args.push("-a");
        }

        let args: Vec<String> = args.into_iter().map(ToString::to_string).collect();

        let crate::git::GitTextOutput {
            stdout,
            stderr,
            success,
        } = crate::git::run_git_checked_async(args, ctx.working_dir.clone()).await?;

        if !success {
            return Ok(ToolOutput {
                content: format!("git branch error: {}", stderr.trim()),
                metadata: None,
            });
        }

        // Parse structured branch data
        let mut branches = Vec::new();
        let mut current_branch: Option<String> = None;

        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // `git branch` prefixes each entry with a two-character status
            // column: `* ` for the checked-out branch, `+ ` for a branch
            // checked out in another worktree, and `  ` otherwise. Strip it
            // before reading the name.
            let (is_current, rest) = if let Some(rest) = trimmed.strip_prefix("* ") {
                (true, rest)
            } else if let Some(rest) = trimmed.strip_prefix("+ ") {
                (false, rest)
            } else {
                (false, trimmed)
            };
            let name = rest.split_whitespace().next().unwrap_or("");
            // A detached HEAD is reported as `* (HEAD detached at <sha>)`; it
            // is not a branch, so it is not listed and leaves `current_branch`
            // unset.
            if name.is_empty() || name.starts_with('(') {
                continue;
            }

            let mut tracking = None;
            if verbose {
                // Parse tracking info from verbose output: "  main                1234abcd [origin/main: ahead 1] ..."
                // Only a bracket opening the field directly after the sha is
                // the upstream, so a commit subject containing brackets is
                // not mistaken for one, and a `]` earlier in the line cannot
                // slice backwards.
                let after_sha = rest
                    .split_once(char::is_whitespace)
                    .and_then(|(_, r)| r.trim_start().split_once(char::is_whitespace))
                    .map(|(_, r)| r.trim_start());
                if let Some(field) = after_sha
                    && let Some(inner) = field.strip_prefix('[')
                    && let Some(close) = inner.find(']')
                    && close > 0
                {
                    tracking = Some(inner[..close].to_string());
                }
            }

            if is_current {
                current_branch = Some(name.to_string());
            }

            branches.push(json!({
                "name": name,
                "current": is_current,
                "tracking": tracking,
            }));
        }

        Ok(ToolOutput {
            content: stdout,
            metadata: Some(json!({
                "branches": branches,
                "current_branch": current_branch,
                "count": branches.len(),
            })),
        })
    }
}
