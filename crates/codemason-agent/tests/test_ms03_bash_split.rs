//! MS-03 regression tests for the bash permission-splitting hardening.
//!
//! SEC-codemason-tools-core-002 follow-up (SECTASKS T-021): `split_bash_command`
//! decides which sub-commands are permission-checked. A `;` or `|` inside a
//! `$( ... )` command substitution used to split the outer invocation into two
//! separately-judged parts, so the payload inside the substitution could be
//! presented as a harmless extra sub-command.

use codemason_agent::session::permissions::split_bash_command;

#[test]
fn test_split_keeps_command_substitution_together() {
    let parts = split_bash_command("echo $(id; whoami)");
    assert_eq!(
        parts,
        vec!["echo $(id; whoami)".to_string()],
        "a `;` inside `$( ... )` must not split the command"
    );
}

#[test]
fn test_split_still_splits_top_level_separators() {
    let parts = split_bash_command("ls; pwd");
    assert_eq!(parts, vec!["ls".to_string(), "pwd".to_string()]);
}

#[test]
fn test_split_splits_single_pipe() {
    // SEC-011: a single `|` (pipeline) is a split point too, so each side of a
    // compound command is judged separately by the permission layer.
    let parts = split_bash_command("cat file | grep needle");
    assert_eq!(
        parts,
        vec!["cat file".to_string(), "grep needle".to_string()]
    );
}

#[test]
fn test_split_still_splits_double_pipe() {
    let parts = split_bash_command("cat file || pwd");
    assert_eq!(parts, vec!["cat file".to_string(), "pwd".to_string()]);
}

#[test]
fn test_split_handles_nested_substitution() {
    let parts = split_bash_command("echo $(echo $(id)) ; pwd");
    assert_eq!(
        parts,
        vec!["echo $(echo $(id))".to_string(), "pwd".to_string()]
    );
}

#[test]
fn test_split_ignores_separator_inside_quotes() {
    let parts = split_bash_command("echo 'a;b'");
    assert_eq!(parts, vec!["echo 'a;b'".to_string()]);
}

#[test]
fn test_split_empty_command_yields_single_empty_part() {
    // An empty input falls through to the "no delimiters" fallback, so it is
    // returned verbatim (one part). Documented here so the edge case is
    // pinned (audit: edge-case coverage gap).
    assert_eq!(split_bash_command(""), vec![String::new()]);
    assert_eq!(split_bash_command("   "), vec![String::new()]);
}

#[test]
fn test_split_lone_separator_yields_no_subcommands() {
    // A bare separator has nothing on either side, so no sub-command is
    // emitted; the input falls through to the verbatim fallback.
    assert_eq!(split_bash_command(";"), vec![";".to_string()]);
    assert_eq!(split_bash_command("&&"), vec!["&&".to_string()]);
}

#[test]
fn test_split_unterminated_substitution_stays_whole() {
    // An unterminated `$(` leaves the substitution depth at 1, so a following
    // `;` must not split: the whole string is one judged part.
    let parts = split_bash_command("echo $(id; whoami");
    assert_eq!(
        parts,
        vec!["echo $(id; whoami".to_string()],
        "an unterminated substitution must not split on an inner `;`"
    );
}

#[test]
fn test_split_ignores_double_ampersand_inside_single_quotes() {
    let parts = split_bash_command("echo 'a && b'");
    assert_eq!(parts, vec!["echo 'a && b'".to_string()]);
}

#[test]
fn test_split_closes_substitution_opened_inside_double_quotes() {
    // A `$(` opened inside double quotes used to never close (the `)` arm
    // required `!in_double_quote`), so the depth stayed at 1 and every later
    // separator was swallowed: `rm -rf x` hid inside the `echo` part and was
    // never judged on its own.
    let parts = split_bash_command("echo \"$(date)\"; rm -rf x");
    assert_eq!(
        parts,
        vec!["echo \"$(date)\"".to_string(), "rm -rf x".to_string()]
    );
}

#[test]
fn test_split_keeps_separator_inside_quoted_substitution() {
    let parts = split_bash_command("echo \"$(echo \"a;b\")\" && ls");
    assert_eq!(
        parts,
        vec!["echo \"$(echo \"a;b\")\"".to_string(), "ls".to_string()]
    );
}

#[test]
fn test_split_keeps_ampersand_in_redirections() {
    // The `&` in `2>&1`, `<&3`, `&>` and `&>>` is part of a redirection, not a
    // background separator. Splitting it produced bogus sub-commands such as
    // `1`, which the permission loop then prompted for (and could grant).
    assert_eq!(
        split_bash_command("cargo build 2>&1 | tail -5"),
        vec!["cargo build 2>&1".to_string(), "tail -5".to_string()]
    );
    assert_eq!(
        split_bash_command("cat <&3; ls &> out; ls &>> log"),
        vec![
            "cat <&3".to_string(),
            "ls &> out".to_string(),
            "ls &>> log".to_string()
        ]
    );
    // SEC-011: a bare background `&` must still split.
    assert_eq!(
        split_bash_command("ls & rm -rf docs/"),
        vec!["ls".to_string(), "rm -rf docs/".to_string()]
    );
}

#[test]
fn test_split_honours_backslash_escapes() {
    // `\>` is a literal argument, so the following `&` backgrounds `echo` and
    // `rm -rf x` is a second command. Treating the escaped `>` as a
    // redirection kept both together and hid `rm` from the permission check.
    assert_eq!(
        split_bash_command("echo \\>&rm -rf x"),
        vec!["echo \\>".to_string(), "rm -rf x".to_string()]
    );
    // An escaped quote opens no quoted region, so the separator after it is
    // live and the next command must be judged on its own.
    assert_eq!(
        split_bash_command("echo \\'; rm -rf x"),
        vec!["echo \\'".to_string(), "rm -rf x".to_string()]
    );
    assert_eq!(
        split_bash_command("echo \\\"; rm -rf x"),
        vec!["echo \\\"".to_string(), "rm -rf x".to_string()]
    );
    // An escaped separator is a literal argument, not a split point.
    assert_eq!(
        split_bash_command(r"echo a\;b \& c\|d"),
        vec![r"echo a\;b \& c\|d".to_string()]
    );
    // An escaped `$(` opens no substitution, so the `;` after it still splits.
    assert_eq!(
        split_bash_command("echo \\$(; rm -rf x"),
        vec!["echo \\$(".to_string(), "rm -rf x".to_string()]
    );
    // An escaped backslash does not escape what follows it.
    assert_eq!(
        split_bash_command(r"echo \\; rm -rf x"),
        vec!["echo \\\\".to_string(), "rm -rf x".to_string()]
    );
}

#[test]
fn test_split_backslash_inside_quotes() {
    // Inside double quotes `\"` does not close the string, so the `;` that
    // follows is still quoted.
    assert_eq!(
        split_bash_command("echo \"a\\\";b\" && ls"),
        vec!["echo \"a\\\";b\"".to_string(), "ls".to_string()]
    );
    // Inside single quotes a backslash is literal: `'\'` is a complete
    // string, so the `;` after it splits.
    assert_eq!(
        split_bash_command("echo '\\'; rm -rf x"),
        vec!["echo '\\'".to_string(), "rm -rf x".to_string()]
    );
    // Inside double quotes `\'` keeps its backslash and the `'` opens nothing.
    assert_eq!(
        split_bash_command("echo \"\\'\"; rm -rf x"),
        vec!["echo \"\\'\"".to_string(), "rm -rf x".to_string()]
    );
}

#[test]
fn test_split_newline_separator_splits_subcommands() {
    // The command runs from a script file, so a newline starts a new command.
    // Leaving it unsplit judged the whole line by its first token.
    assert_eq!(
        split_bash_command("ls\nrm -rf docs"),
        vec!["ls".to_string(), "rm -rf docs".to_string()]
    );
    assert_eq!(
        split_bash_command("ls\r\nrm -rf docs"),
        vec!["ls".to_string(), "rm -rf docs".to_string()]
    );
    // A newline inside quotes is literal, not a separator.
    assert_eq!(
        split_bash_command("echo 'a\nb'\nid"),
        vec!["echo 'a\nb'".to_string(), "id".to_string()]
    );
    // A newline inside a command substitution stays part of the outer command.
    assert_eq!(
        split_bash_command("echo $(id\nwhoami)"),
        vec!["echo $(id\nwhoami)".to_string()]
    );
    // A backslash-newline continuation is not a separator.
    assert_eq!(
        split_bash_command("echo a\\\nb"),
        vec!["echo a\\\nb".to_string()]
    );
}
