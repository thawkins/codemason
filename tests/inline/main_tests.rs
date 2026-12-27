//! Inline tests for `main.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file.

use clap::{Arg, CommandFactory};
use codemason_research::cli::{PROGRAM_SWITCHES, PROGRAM_VALUE_FLAGS};

use super::Cli;

/// The long names of `arg`, its aliases too, as they are typed.
fn long_names(arg: &Arg) -> Vec<String> {
    let aliases = arg.get_all_aliases().unwrap_or_default();
    let names = arg.get_long().into_iter().chain(aliases);
    names.map(|name| format!("--{name}")).collect()
}

/// A replayed `research create` leaves out the flags of the program, so its lists
/// must have every flag that clap accepts there: a missing one ends up in the
/// topic.
#[test]
fn test_a_replay_knows_every_global_flag() {
    let command = Cli::command();
    let (mut switches, mut with_value) = (Vec::new(), Vec::new());
    for arg in command.get_arguments().filter(|arg| arg.is_global_set()) {
        if arg.get_action().takes_values() {
            with_value.extend(long_names(arg));
        } else {
            switches.extend(long_names(arg));
        }
    }
    assert!(!switches.is_empty() && !with_value.is_empty());
    for (wanted, known) in [
        (&mut switches, PROGRAM_SWITCHES),
        (&mut with_value, PROGRAM_VALUE_FLAGS),
    ] {
        let mut known = known.to_vec();
        known.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(
            *wanted, known,
            "flags of clap, and those a replay leaves out"
        );
    }
}

/// The next start reports a session that could not save when it lost its display.
#[test]
fn test_only_a_lost_display_without_a_save_is_no_clean_exit() {
    let lost = |saved| {
        let cause = None;
        Err(codemason_gui::GuiLaunchError::DisplayLost { saved, cause }.into())
    };
    assert!(super::is_clean_exit(&Ok(())));
    assert!(super::is_clean_exit(&Err(anyhow::anyhow!("bad config"))));
    assert!(super::is_clean_exit(&lost(true)));
    assert!(!super::is_clean_exit(&lost(false)));
}

/// The end of the program after its display was lost without a save, in a process of its own.
#[test]
fn test_a_lost_display_without_a_save_is_said_once() -> anyhow::Result<()> {
    const CHILD: &str = "CODEMASON_TEST_LOST_DISPLAY";
    if std::env::var_os(CHILD).is_some() {
        let (saved, cause) = (false, Some("broken".to_string()));
        let lost = codemason_gui::GuiLaunchError::DisplayLost { saved, cause };
        return super::program_end(super::window_end(Err(lost.into())));
    }
    let name = concat!(
        module_path!(),
        "::test_a_lost_display_without_a_save_is_said_once"
    );
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .arg(name.split_once("::").map_or(name, |(_, name)| name))
        .env(CHILD, "1")
        .output()?;
    let mut said = String::from_utf8_lossy(&output.stderr).into_owned();
    said.push_str(&String::from_utf8_lossy(&output.stdout));
    assert_eq!(
        said.matches("nothing was saved (broken)").count(),
        1,
        "{said}"
    );
    assert_ne!(output.status.code(), Some(0), "{said}");
    Ok(())
}
