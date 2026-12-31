//! Starts the built `cdmn` binary with an environment of its own.
//!
//! A test that starts a job starts an agent, and an agent sends its prompt to
//! whatever provider the environment names. So the child inherits nothing but
//! what a process needs to run: no provider key, no base URL, no token.

use std::path::Path;
use std::process::Command;

/// What the child takes over from the test process: where programs are, what
/// Windows needs to open a socket, and where a coverage run writes.
const INHERITED: [&str; 3] = ["PATH", "SystemRoot", "LLVM_PROFILE_FILE"];

/// The names of the variables a child of [`bare_cdmn`] may have.
#[cfg(target_os = "linux")]
pub const ALLOWED: [&str; 9] = [
    INHERITED[0],
    INHERITED[1],
    INHERITED[2],
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "OLLAMA_HOST",
    "HTTPS_PROXY",
];

/// A proxy address where nothing listens. A child that has it as `HTTPS_PROXY`
/// cannot reach any https server, whatever its config says.
pub const NO_PROXY_THERE: &str = "http://127.0.0.1:1";

/// A `cdmn` command that works in `root` and keeps its profile there: `home`,
/// `config`, `data` and `cache`.
pub fn bare_cdmn(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cdmn"));
    command.env_clear().current_dir(root);
    for name in INHERITED {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        // Nothing listens there, so a job that starts reaches no model.
        .env("OLLAMA_HOST", "http://127.0.0.1:1")
        // Nor does the download of prices, or any other, reach the internet.
        .env("HTTPS_PROXY", NO_PROXY_THERE);
    command
}
