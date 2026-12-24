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
