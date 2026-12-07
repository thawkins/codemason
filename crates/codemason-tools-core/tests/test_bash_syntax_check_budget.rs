//! The layer-4 syntax check (`bash -n`) is a process spawn, so its budget has to
//! cover a cold shell start, not just a parse.
//!
//! At one second a loaded Windows runner exceeded the budget while spawning
//! `bash.exe` and a valid `echo canonical` was refused as unparsable
//! ("Bash syntax check timed out"), which surfaced as a flaky
//! `codemason-agent` test failure. These tests pin the budget and check that an
//! ordinary command still validates end to end through the public entry point.

use std::path::Path;

use codemason_tools_core::bash::{SYNTAX_CHECK_TIMEOUT, validate_shell_command};

#[test]
fn test_bash_syntax_check_budget_outlasts_a_cold_shell_spawn() {
    // A one-second budget refused a valid command on a loaded Windows runner,
    // where starting `bash.exe` costs far more than parsing `echo`. The check
    // must tolerate a cold, contended spawn.
    assert!(
        SYNTAX_CHECK_TIMEOUT >= std::time::Duration::from_secs(5),
        "the syntax-check budget must cover a cold shell spawn on a loaded \
         machine, not just a parse: {SYNTAX_CHECK_TIMEOUT:?}"
    );
}

#[test]
fn test_bash_syntax_check_budget_stays_below_the_command_timeout() {
    // A genuinely hung parser is bounded by this budget, so it must stay well
    // under the 120 s a command itself may take - otherwise a wedged `bash -n`
    // would cost as much as the command it was checking.
    assert!(
        SYNTAX_CHECK_TIMEOUT < std::time::Duration::from_secs(120),
        "the syntax-check budget must bound a hung parser well below the \
         command timeout: {SYNTAX_CHECK_TIMEOUT:?}"
    );
}

#[tokio::test]
async fn test_bash_syntax_check_accepts_a_command_the_shell_parses() {
    // The exact command the Windows runner refused: valid, and it must pass
    // every layer rather than being rejected by the syntax check.
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    validate_shell_command("echo canonical", cwd)
        .await
        .expect("a command the shell parses must validate");
}
