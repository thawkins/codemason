//! What happens when the X server goes away under the window: the app ends as when its
//! window is closed, and a real panic stays one. What ends a process is run in a
//! process of its own, this test program again, with the stand-in for a window.

#[path = "support/mod.rs"]
#[allow(dead_code)]
mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use codemason_agent::event::EventBus;
use codemason_gui::display_loss::{self, is_server_gone};
use codemason_gui::{GuiLaunch, GuiLaunchError, SharedShell, Shell, main_thread_channel};

const WAIT: Duration = Duration::from_millis(500);

/// A display on this computer over TCP, and its name.
fn display() -> (TcpListener, String) {
    loop {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        // Displays are counted from port 6000.
        if let Some(number) = port.checked_sub(6000) {
            return (listener, format!("127.0.0.1:{number}.0"));
        }
    }
}

/// Lets a display answer each client with `answer`, or close without one.
fn serve(listener: TcpListener, answer: &'static [u8]) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("client");
            stream.read_exact(&mut [0; 12]).expect("greeting");
            stream.write_all(answer).expect("answer");
        }
    });
}

#[test]
fn test_display_loss_a_server_that_answers_is_there() {
    let (listener, name) = display();
    serve(listener, &[0]);
    assert!(!is_server_gone(&name, WAIT), "it refuses, but it is there");
}

#[test]
fn test_display_loss_a_server_that_does_not_take_a_client_is_gone() {
    let (listener, name) = display();
    drop(listener);
    assert!(is_server_gone(&name, WAIT), "nobody listens");
    let (listener, name) = display();
    serve(listener, &[]);
    assert!(is_server_gone(&name, WAIT), "it closes");
}

#[test]
fn test_display_loss_in_doubt_the_server_is_there() {
    let (_listener, slow) = display();
    for name in [&*slow, "", "wayland-0", ":", ":x", "127.0.0.1:65535"] {
        assert!(!is_server_gone(name, WAIT), "{name:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn test_display_loss_a_local_server() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    // No display has such a number, and no other process has this one.
    let number = 20_000 + std::process::id() % 40_000;
    let names = [format!(":{number}"), format!("unix:{number}.0")];
    for name in &names {
        assert!(is_server_gone(name, WAIT), "{name}");
    }
    let address = SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}"));
    let listener = UnixListener::bind_addr(&address.expect("address")).expect("bind");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("client");
            stream.read_exact(&mut [0; 12]).expect("greeting");
            stream.write_all(&[1]).expect("answer");
        }
    });
    for name in &names {
        assert!(!is_server_gone(name, WAIT), "{name}");
    }
}

/// What the child process does, and the folder it writes to.
const ACT: &str = "CODEMASON_TEST_DISPLAY_LOSS";
const FOLDER: &str = "CODEMASON_TEST_DISPLAY_LOSS_DIR";

/// Runs [`test_display_loss_child`] doing `act` in a process of its own, where
/// `DISPLAY` is `display`.
fn child(act: &str, display: &str, folder: &Path) -> Output {
    Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .arg(concat!(module_path!(), "::test_display_loss_child").replace("all::", ""))
        .env(ACT, act)
        .env(FOLDER, folder)
        .env("DISPLAY", display)
        .output()
        .expect("run the child")
}

/// The stand-in for the program: `act` is done on the thread of the window, by the
/// window toolkit unless it says otherwise.
#[test]
fn test_display_loss_child() {
    let (Ok(act), Some(folder)) = (std::env::var(ACT), std::env::var_os(FOLDER)) else {
        return;
    };
    let folder = std::path::PathBuf::from(folder);
    std::panic::set_hook(Box::new(|info| {
        display_loss::end_if_lost();
        eprintln!("REPORT {info}");
    }));
    let (launcher, host) = main_thread_channel();
    let program = std::thread::spawn({
        let folder = folder.clone();
        move || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let result = runtime.block_on(async {
                let mut app = support::make_app();
                app.history_file_path = Some(folder.join("history"));
                app.input_history.push("typed before".to_string());
                app.history_dirty = true;
                let launch = GuiLaunch {
                    app,
                    events: EventBus::default().subscribe(),
                    logs: codemason_app_core::log_channel::tui_log_channel(4).1,
                    runtime: tokio::runtime::Handle::current(),
                };
                launcher.launch(launch).await
            });
            if matches!(result, Err(GuiLaunchError::DisplayLost)) {
                // The process must not end before the program has.
                std::thread::sleep(Duration::from_millis(300));
                std::fs::write(folder.join("lost"), "").expect("write");
            }
            drop(launcher);
        }
    });
    host.serve_watched(|launch, watch, channel| {
        let (_agent, events) = tokio::sync::mpsc::unbounded_channel();
        let shell = Shell::new(launch.app).with_sources(events, launch.logs, launch.runtime);
        let shell = SharedShell::new(shell);
        watch.arm(shell.downgrade(), channel.clone(), act != "wayland");
        match act.as_str() {
            "exit" => std::process::exit(1),
            "app panic" => {
                let _app = display_loss::app_code();
                panic!("of the app");
            }
            "panic elsewhere" => {
                let other = std::thread::spawn(|| panic!("of a job"));
                assert!(other.join().is_err());
            }
            "panic, then the toolkit" => {
                let caught = std::panic::catch_unwind(|| {
                    let _app = display_loss::app_code();
                    panic!("of the app");
                });
                assert!(caught.is_err());
                panic!("of the toolkit");
            }
            "panic, then an exit" => {
                struct Exits;
                impl Drop for Exits {
                    fn drop(&mut self) {
                        std::process::exit(1);
                    }
                }
                let _exits = Exits;
                let _app = display_loss::app_code();
                panic!("of the app");
            }
            "error" => return Err(GuiLaunchError::Backend("broken".to_string())),
            "close" => {}
            _ => panic!("of the toolkit"),
        }
        Ok(())
    });
    program.join().expect("program");
    eprintln!("RETURNED");
}

/// How the child has ended: its exit code, whether a panic was reported, whether the
/// history was saved and whether the program was told of the loss and could finish.
fn end_of(act: &str, display: &str) -> (Option<i32>, bool, bool, bool) {
    let folder = tempfile::tempdir().expect("folder");
    let output = child(act, display, folder.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let history = std::fs::read_to_string(folder.path().join("history")).unwrap_or_default();
    (
        output.status.code(),
        stderr.contains("REPORT"),
        history.contains("typed before"),
        folder.path().join("lost").exists(),
    )
}

/// The name of a display that is gone.
fn lost_display() -> String {
    display().1
}

#[test]
fn test_display_loss_as_a_panic_of_the_toolkit_ends_in_order() {
    let end = end_of("panic", &lost_display());
    assert_eq!(end, (Some(0), false, true, true));
}

#[test]
fn test_display_loss_as_an_exit_of_the_toolkit_ends_in_order() {
    let end = end_of("exit", &lost_display());
    assert_eq!(end, (Some(1), false, true, true));
}

#[test]
fn test_display_loss_a_real_panic_stays_one() {
    let (listener, there) = display();
    serve(listener, &[0]);
    let gone = lost_display();
    // Each of them but for one thing a lost display.
    for (act, display) in [
        ("panic", &there),
        ("wayland", &gone),
        ("app panic", &gone),
        ("panic, then the toolkit", &gone),
    ] {
        let end = end_of(act, display);
        assert_eq!(end, (Some(101), true, false, false), "{act}");
    }
    let end = end_of("panic, then an exit", &gone);
    assert_eq!(end, (Some(1), true, false, false), "while it unwinds");
    let end = end_of("panic elsewhere", &gone);
    assert_eq!(end, (Some(0), true, false, false), "of another thread");
}

#[test]
fn test_display_loss_is_over_when_the_window_is_closed() {
    let end = end_of("close", &lost_display());
    assert_eq!(end, (Some(0), false, false, false));
}

/// The toolkit has returned then, after it has run the exit steps itself.
#[test]
fn test_display_loss_as_an_error_of_the_toolkit() {
    let (listener, there) = display();
    serve(listener, &[0]);
    let end = end_of("error", &there);
    assert_eq!(end, (Some(0), false, false, false), "it is there");
    let end = end_of("error", &lost_display());
    assert_eq!(end, (Some(0), false, false, true));
}
