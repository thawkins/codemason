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
    // One that is going down still takes a client and closes, and then refuses.
    let (listener, name) = display();
    listener.set_nonblocking(true).expect("nonblocking");
    std::thread::spawn(move || {
        let end = std::time::Instant::now() + WAIT / 5;
        while std::time::Instant::now() < end {
            drop(listener.accept());
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    assert!(is_server_gone(&name, WAIT), "it goes down");
}

/// `ssh -X` closes the connection of a client that does not authorize itself, and a
/// proxy may as well. The display behind it is there.
#[test]
fn test_display_loss_a_server_that_closes_without_an_answer_is_there() {
    let (listener, name) = display();
    serve(listener, &[]);
    assert!(!is_server_gone(&name, WAIT));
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

/// A client of a frozen server waits without end once its queue is full.
#[cfg(target_os = "linux")]
#[test]
fn test_display_loss_a_frozen_server_is_there_after_the_time_limit() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    let number = 20_000 + std::process::id() % 40_000;
    let address = SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}"));
    let address = address.expect("address");
    let _frozen = UnixListener::bind_addr(&address).expect("bind");
    let (queued, queue) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(stream) = UnixStream::connect_addr(&address) {
            queued.send(stream).expect("send");
        }
    });
    let mut waiting = Vec::new();
    while let Ok(stream) = queue.recv_timeout(WAIT) {
        waiting.push(stream);
    }
    let (answer, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || answer.send(is_server_gone(&format!(":{number}"), WAIT)));
    assert_eq!(answered.recv_timeout(WAIT * 2), Ok(false));
}

/// Without a socket of this computer, `:N` is also looked for at port 6000 + N, as xcb
/// does. `unix:N` is not.
#[cfg(target_os = "linux")]
#[test]
fn test_display_loss_a_local_name_of_a_server_with_a_port() {
    let (listener, name) = display();
    serve(listener, &[1]);
    let number = name.replace("127.0.0.1:", "");
    assert!(!is_server_gone(&format!(":{number}"), WAIT));
    assert!(is_server_gone(&format!("unix:{number}"), WAIT));
    assert!(is_server_gone(&format!("unix/:{number}"), WAIT));
    assert!(is_server_gone(&format!("unix/127.0.0.1:{number}"), WAIT));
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
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .try_init();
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
            if let Err(err) = result {
                let is_loss = matches!(err, GuiLaunchError::DisplayLost { .. });
                // The process must not end before the program has.
                std::thread::sleep(Duration::from_millis(300));
                let file = if is_loss { "lost" } else { "error" };
                std::fs::write(folder.join(file), err.to_string()).expect("write");
            }
            drop(launcher);
        }
    });
    host.serve_watched(|launch, watch, channel| {
        let (_agent, events) = tokio::sync::mpsc::unbounded_channel();
        let shell = Shell::new(launch.app).with_sources(events, launch.logs, launch.runtime);
        let shell = SharedShell::new(shell);
        watch.arm(
            shell.downgrade(),
            channel.clone(),
            !["wayland", "exit without x11"].contains(&&*act),
        );
        match act.as_str() {
            "exit" | "exit without x11" => std::process::exit(1),
            "exit while drawing" => {
                let _drawn = shell.shell().borrow_mut();
                std::process::exit(1);
            }
            #[cfg(target_os = "linux")]
            "exit without threads" => {
                refuse_threads();
                std::process::exit(1);
            }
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

/// Leaves this process so little memory that it cannot start a thread any more.
#[cfg(target_os = "linux")]
fn refuse_threads() {
    let status = std::fs::read_to_string("/proc/self/status").expect("status");
    let size = status.lines().find_map(|line| line.strip_prefix("VmSize:"));
    let size = size.and_then(|size| size.trim().strip_suffix(" kB"));
    let limit = (size.expect("size").parse::<u64>().expect("number") + 1024) * 1024;
    let limited = Command::new("prlimit")
        .arg(format!("--pid={}", std::process::id()))
        .arg(format!("--as={limit}"))
        .status();
    assert!(limited.expect("prlimit").success());
    // The stacks of ended threads are used again.
    let park = || std::thread::Builder::new().spawn(std::thread::park);
    while park().is_ok() {}
}

/// What the program was told of the window's end, in `file`.
fn told(act: &str, display: &str, file: &str) -> String {
    let folder = tempfile::tempdir().expect("folder");
    child(act, display, folder.path());
    std::fs::read_to_string(folder.path().join(file)).unwrap_or_default()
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

/// An exit of the window's thread means the loss of the display only for X11. On macOS
/// each normal quit is one.
#[test]
fn test_display_loss_an_exit_without_x11_is_none() {
    let end = end_of("exit without x11", &lost_display());
    assert_eq!(end, (Some(1), false, false, false));
}

/// Then the shell is in use, and nothing can be saved. The program is told so.
#[test]
fn test_display_loss_while_the_app_draws_says_that_nothing_is_saved() {
    let end = end_of("exit while drawing", &lost_display());
    assert_eq!(end, (Some(1), false, false, true));
    let told_while = told("exit while drawing", &lost_display(), "lost");
    assert!(told_while.contains("nothing was saved"), "{told_while}");
    let told_else = told("exit", &lost_display(), "lost");
    assert!(!told_else.contains("nothing was saved"), "{told_else}");
}

/// The program still hears of it, and nothing is logged on the thread that ends, where the
/// buffer of the log is gone.
#[cfg(target_os = "linux")]
#[test]
fn test_display_loss_without_a_thread_to_save_on_says_so() {
    let end = end_of("exit without threads", &lost_display());
    assert_eq!(end, (Some(1), false, false, true));
    let told = told("exit without threads", &lost_display(), "lost");
    assert!(told.contains("nothing was saved ("), "{told}");
}

#[test]
fn test_display_loss_a_real_panic_stays_one() {
    let (listener, there) = display();
    serve(listener, &[0]);
    let (listener, closes) = display();
    serve(listener, &[]);
    let gone = lost_display();
    // Each of them but for one thing a lost display.
    for (act, display) in [
        ("panic", &there),
        ("panic", &closes),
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

/// The toolkit has returned then. What it said is passed on either way.
#[test]
fn test_display_loss_as_an_error_of_the_toolkit() {
    let (listener, there) = display();
    serve(listener, &[0]);
    let end = end_of("error", &there);
    assert_eq!(end, (Some(0), false, false, false), "it is there");
    let (listener, closes) = display();
    serve(listener, &[]);
    let end = end_of("error", &closes);
    assert_eq!(end, (Some(0), false, false, false), "it closes");
    assert!(told("error", &closes, "error").contains("broken"));
    let end = end_of("error", &lost_display());
    assert_eq!(end, (Some(0), false, false, true));
    assert!(told("error", &lost_display(), "lost").contains("broken"));
}

/// The hooks of the app's egui plugins run outside of the shell, in the toolkit's calls.
#[test]
fn test_display_loss_the_hooks_of_our_plugins_are_the_apps_own_code() {
    let mut hooks = 0;
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source");
            let Some((_, plugin)) = source.split_once("::Plugin for ") else {
                continue;
            };
            let plugin = plugin.split("\n}\n").next().unwrap_or_default();
            for hook in plugin.split("\n    fn ").skip(1) {
                if !hook.starts_with("debug_name") {
                    hooks += 1;
                    let marked = hook.contains("let _app = crate::display_loss::app_code();");
                    assert!(marked, "{}: {hook}", path.display());
                }
            }
        }
    }
    assert!(hooks >= 7, "found {hooks}");
}
