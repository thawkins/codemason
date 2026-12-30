//! `cdmn-desk`: captures the windows that a person has chosen.
//!
//! The codemason app starts it and speaks with it over standard input and output,
//! see [`codemason_desk::protocol`]. It ends with its standard input, and with it
//! every capture. It never captures a window that the person did not choose in the
//! desktop's own dialog, and it writes no file.

#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod capture;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::run()
}

/// There is no capture for this system yet; the app learns it from the first line.
#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    use std::io::Write as _;

    use codemason_desk::protocol::{Answer, Reply};

    let answer = Answer {
        id: None,
        reply: Reply::Ready { supported: false },
    };
    writeln!(std::io::stdout(), "{}", serde_json::to_string(&answer)?)?;
    Ok(())
}
