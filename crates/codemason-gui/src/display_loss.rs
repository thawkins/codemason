//! An orderly end when the connection to the X display is lost.
//!
//! When an X server goes away under a program, nothing returns to the program:
//!
//! - libX11 calls the C function `exit` from the call that has noticed it, which is
//!   most often the event loop waiting for input;
//! - winit panics where it unwraps the error of an X request, as it does when it asks
//!   for the size of a window that is being closed.
//!
//! Either way the input history, the layout and the place of the window were not saved,
//! the MCP servers were not stopped, and the next start reported a crash.
//!
//! [`Watch`] stands guard while a window of X11 runs. The first case is caught by a
//! thread-local value: glibc drops those of the calling thread first thing in `exit`.
//! With a C library that does not, the program ends as it did before. For a window that
//! is not one of X11 nothing is caught: the values are dropped elsewhere as well, and on
//! macOS each normal quit is an `exit` with the window still there.
//! The second case is caught by the panic hook of the program, which asks
//! [`end_if_lost`]. Both do what closing the window does, tell the program so
//! ([`GuiLaunchError::DisplayLost`]) and wait for it to finish.
//!
//! A panic counts as a lost display only when all of this holds, and not for what its
//! message says: it is on the thread of the window, that window is one of X11, the code
//! that runs is not the app's own ([`app_code`]: the shell, the hooks of its egui plugins
//! and its handler of GPU errors), no other panic came before it, and connections to the
//! X server are refused ([`is_server_gone`]). Everything else stays a panic.
//!
//! Dependencies: `eframe` (the kind of the display), the standard library (sockets, to
//! ask the X server) and `tokio`'s oneshot, on which the launch waits.

use std::cell::{Cell, RefCell};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::rc::Weak;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::main_thread::LaunchRequest;
use crate::{GuiLaunchError, Shell};

/// The longest the program may take to finish once the shell has done its part. It is
/// longer than the exit safety net takes to end it
/// (`codemason_app_core::app::quit::FORCE_EXIT_AFTER`).
const FINISH_WAIT: Duration = Duration::from_secs(5);

/// How long it may take to find out whether the X server is there.
const PROBE_WAIT: Duration = Duration::from_secs(2);

thread_local! {
    /// How many calls into the app's own code are running on this thread.
    static APP_CODE: Cell<u32> = const { Cell::new(0) };
    /// Whether a panic of this thread was judged to be a real one.
    static HAD_PANIC: Cell<bool> = const { Cell::new(false) };
    /// Whether the shell has handed out its exit steps since the window is watched.
    static HAS_SAVED: Cell<bool> = const { Cell::new(false) };
    /// What to do when the display is lost, while a window runs on this thread.
    static AT_EXIT: RefCell<AtExit> = const { RefCell::new(AtExit(None)) };
}

/// Runs its [`Ending`] when the thread ends, which `exit` makes it do.
#[derive(Debug)]
struct AtExit(Option<Ending>);

impl Drop for AtExit {
    fn drop(&mut self) {
        // A panic that is ending the thread has been reported and stays what it is.
        if let Some(ending) = self.0.take()
            && !std::thread::panicking()
        {
            ending.run();
        }
    }
}

/// The two ends of a launch that the window's thread holds.
#[derive(Debug, Clone)]
pub struct Launch {
    /// Takes the result of the window, once.
    done: Arc<Mutex<Option<oneshot::Sender<Result<(), GuiLaunchError>>>>>,
    /// Reads as closed when the program has finished and dropped its launcher.
    host: Arc<Mutex<mpsc::Receiver<LaunchRequest>>>,
}

impl Launch {
    /// The ends of one launch.
    ///
    /// # Arguments
    ///
    /// * `done` - takes the result of the window.
    /// * `host` - where launches come from.
    pub(crate) fn new(
        done: oneshot::Sender<Result<(), GuiLaunchError>>,
        host: Arc<Mutex<mpsc::Receiver<LaunchRequest>>>,
    ) -> Self {
        Self {
            done: Arc::new(Mutex::new(Some(done))),
            host,
        }
    }

    /// Give the result of the window to the program, unless it has one.
    pub(crate) fn finish(&self, result: Result<(), GuiLaunchError>) {
        let done = self
            .done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(done) = done {
            let _ = done.send(result); // INTENTIONAL: a dropped receiver means run_gui is gone
        }
    }

    /// Wait until the program has finished, at most `wait`.
    fn wait_for_program(&self, wait: Duration) {
        let host = self.host.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = host.recv_timeout(wait); // INTENTIONAL: closed or too late, both end the wait
    }
}

/// How the program ends when the display is lost.
#[derive(Debug)]
struct Ending {
    shell: Weak<RefCell<Shell>>,
    launch: Launch,
}

impl Ending {
    /// Do what closing the window does, and wait for the program to finish.
    fn run(self) {
        let shell = self.shell.upgrade();
        let mut shell = shell.as_ref().map(|shell| shell.try_borrow_mut());
        // The shell is in use when the display was lost while it was drawing.
        let steps = shell.as_mut().and_then(|shell| {
            let shell = shell.as_mut().ok()?;
            shell.app_mut().quit();
            shell.exit_steps()
        });
        let saved = HAS_SAVED.get();
        let launch = &self.launch;
        // On a thread of its own: in `exit`, some thread-local values that tokio and
        // others need are gone from this one.
        std::thread::scope(|scope| {
            let finish = std::thread::Builder::new().spawn_scoped(scope, move || {
                if let Some(steps) = steps {
                    steps.run();
                }
                launch.finish(Err(GuiLaunchError::DisplayLost { saved, cause: None }));
                launch.wait_for_program(FINISH_WAIT);
            });
            match finish {
                Ok(finish) => {
                    let _ = finish.join(); // INTENTIONAL: a panic in there was reported
                }
                // Not logged: the buffer of the log may be gone from this thread.
                Err(err) => {
                    launch.finish(Err(GuiLaunchError::DisplayLost {
                        saved: false,
                        cause: Some(format!("no thread to save on: {err}")),
                    }));
                    launch.wait_for_program(FINISH_WAIT);
                }
            }
        });
    }
}

/// Stands guard over the window of this thread until it is dropped.
#[derive(Debug)]
pub struct Watch(());

impl Watch {
    /// Start to watch, before the window toolkit runs. Nothing is caught before
    /// [`Self::arm`] is called.
    ///
    /// # Returns
    ///
    /// The guard to hold while the toolkit runs.
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }

    /// Catch the loss of the display from now on, if the window is one of X11.
    ///
    /// # Arguments
    ///
    /// * `shell` - the shell that the window shows.
    /// * `launch` - where to say how it has ended.
    /// * `x11` - whether the window is one of X11.
    pub fn arm(&self, shell: Weak<RefCell<Shell>>, launch: Launch, x11: bool) {
        if x11 {
            HAS_SAVED.set(false);
            AT_EXIT.with_borrow_mut(|at_exit| at_exit.0 = Some(Ending { shell, launch }));
        }
    }

    /// Stop to watch, after the window toolkit has returned an error.
    ///
    /// # Arguments
    ///
    /// * `err` - the error.
    ///
    /// # Returns
    ///
    /// The loss of the display with `err` as its cause if the window was one of an X
    /// server that is gone, else `err`.
    #[must_use]
    pub fn explain(self, err: GuiLaunchError) -> GuiLaunchError {
        if take_ending().is_some() && is_display_gone() {
            tracing::warn!(error = %err, "the window has ended because its display is gone");
            GuiLaunchError::DisplayLost {
                saved: HAS_SAVED.get(),
                cause: Some(err.to_string()),
            }
        } else {
            err
        }
    }
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        take_ending();
    }
}

/// Take what was to be done at a loss of the display; it is not done then.
fn take_ending() -> Option<Ending> {
    let ending = AT_EXIT.try_with(|at_exit| at_exit.try_borrow_mut().ok()?.0.take());
    ending.ok().flatten() // INTENTIONAL: no value is left in `exit`, which has used it
}

/// Note that the shell has handed out its exit steps, which save.
pub(crate) fn note_saved() {
    HAS_SAVED.set(true);
}

/// Marks the app's own code while it runs, as opposed to that of the window toolkit.
#[derive(Debug)]
pub struct AppCode(());

/// Say that the app's own code runs until the guard is dropped: a panic in it is one of
/// the app, whatever became of the display.
///
/// # Returns
///
/// The guard.
#[must_use]
pub fn app_code() -> AppCode {
    begin_app_code();
    AppCode(())
}

/// Begin the app's own code without a guard; [`end_app_code`] ends it.
pub(crate) fn begin_app_code() {
    APP_CODE.set(APP_CODE.get().saturating_add(1));
}

impl Drop for AppCode {
    fn drop(&mut self) {
        end_app_code();
    }
}

/// End what [`begin_app_code`] has begun.
pub(crate) fn end_app_code() {
    APP_CODE.set(APP_CODE.get().saturating_sub(1));
}

/// End the program in an orderly way if the panic that is under way only says that the
/// display is gone. For the panic hook, before it reports anything.
///
/// It returns when this is a real panic. Otherwise it does not: the shell and the
/// program finish as when the window is closed, and the process ends with code 0.
pub fn end_if_lost() {
    let is_loss = APP_CODE.get() == 0
        && !HAD_PANIC.get()
        && AT_EXIT
            .try_with(|it| {
                let at_exit = it.try_borrow().ok();
                at_exit.is_some_and(|it| it.0.is_some())
            })
            .unwrap_or(false)
        && is_display_gone();
    let Some(ending) = is_loss.then(take_ending).flatten() else {
        HAD_PANIC.set(true);
        return;
    };
    ending.run();
    // Not from this thread: `exit` would drop the window toolkit here, which would talk
    // to the display again.
    std::thread::spawn(|| std::process::exit(0));
    loop {
        std::thread::park();
    }
}

/// Whether the X server that `DISPLAY` names is gone.
fn is_display_gone() -> bool {
    std::env::var("DISPLAY").is_ok_and(|name| is_server_gone(&name, PROBE_WAIT))
}

/// Whether the X server of a display is gone: connections are refused at the addresses
/// where xcb would look for it.
///
/// In doubt it is there: a name that is not understood, a server that is slow, and one
/// that closes the connection without a word. `ssh -X` does that, as this client does not
/// authorize itself. A server that is going down does it too, but refuses soon, so the
/// question is asked again until the time is over.
///
/// # Arguments
///
/// * `name` - the display as `DISPLAY` has it, such as `:0` or `localhost:10.0`.
/// * `limit` - the longest that this may take.
///
/// # Returns
///
/// Whether it is certain that there is no server.
#[must_use]
pub fn is_server_gone(name: &str, limit: Duration) -> bool {
    let Some(display) = Display::parse(name) else {
        return false;
    };
    let (answer, answered) = mpsc::channel();
    // On a thread that is left behind when it hangs: looking up a name and connecting to
    // a local server that is frozen have no time limit of their own.
    let asks = std::thread::Builder::new().spawn(move || {
        let _ = answer.send(display.is_gone(limit)); // INTENTIONAL: it came too late
    });
    asks.is_ok() && answered.recv_timeout(limit) == Ok(true)
}

/// What came of asking for an X server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A server has answered.
    Answered,
    /// Something is there that has not answered, or it cannot be told.
    InDoubt,
    /// Nobody listens there.
    Refused,
}

/// The name of a display, `[protocol/][host]:number[.screen]`.
#[derive(Debug)]
struct Display {
    /// The socket of this computer, for a local display.
    is_local: bool,
    /// The host to ask over TCP, if any.
    host: Option<String>,
    number: u16,
}

impl Display {
    /// Read the name as xcb does (`_xcb_parse_display` and `_xcb_open` of libxcb 1.15).
    fn parse(name: &str) -> Option<Self> {
        let (host, number) = name.rsplit_once(':')?;
        let (protocol, host) = match host.rsplit_once('/') {
            Some((protocol, host)) => (Some(protocol), host),
            None => (None, host),
        };
        let number = number.split_once('.').map_or(number, |(number, _)| number);
        let is_local = protocol == Some("unix") || matches!(host, "" | "unix");
        let host = match host {
            // Tried when there is no such socket.
            "" if protocol.is_none() => Some("localhost".to_string()),
            host => (!is_local).then(|| host.to_string()),
        };
        Some(Self {
            is_local,
            host,
            number: number.parse().ok()?,
        })
    }

    /// Ask until it is certain that the server is there or not, or `limit` is over.
    fn is_gone(&self, limit: Duration) -> bool {
        const PAUSE: Duration = Duration::from_millis(20);
        let start = Instant::now();
        loop {
            match self.ask(limit) {
                Asked::Answered => return false,
                Asked::Refused => return true,
                Asked::InDoubt if start.elapsed() + PAUSE >= limit => return false,
                Asked::InDoubt => std::thread::sleep(PAUSE),
            }
        }
    }

    /// Ask at all addresses once.
    fn ask(&self, limit: Duration) -> Asked {
        let mut asked = Vec::new();
        if self.is_local {
            ask_local(self.number, limit, &mut asked);
        }
        if let Some(host) = &self.host
            && let Some(port) = self.number.checked_add(6000)
            && let Ok(addresses) = (host.as_str(), port).to_socket_addrs()
        {
            asked.extend(addresses.filter_map(|address| {
                greet(TcpStream::connect_timeout(&address, limit), |stream| {
                    stream.set_read_timeout(Some(limit))
                })
            }));
        }
        if asked.contains(&Asked::Answered) {
            Asked::Answered
        } else if asked.is_empty() || asked.contains(&Asked::InDoubt) {
            Asked::InDoubt
        } else {
            Asked::Refused
        }
    }
}

/// Ask at the sockets of display `number` of this computer. Linux has two.
#[cfg(unix)]
fn ask_local(number: u16, limit: Duration, asked: &mut Vec<Asked>) {
    use std::os::unix::net::{SocketAddr, UnixStream};

    let path = format!("/tmp/.X11-unix/X{number}");
    let ask = |address: std::io::Result<SocketAddr>| {
        greet(
            address.and_then(|address| UnixStream::connect_addr(&address)),
            |stream| stream.set_read_timeout(Some(limit)),
        )
    };
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::net::SocketAddrExt;
        asked.extend(ask(SocketAddr::from_abstract_name(&path)));
    }
    asked.extend(ask(SocketAddr::from_pathname(&path)));
}

/// Without sockets of this kind there is no such display.
#[cfg(not(unix))]
fn ask_local(_number: u16, _limit: Duration, _asked: &mut Vec<Asked>) {}

/// Greet the X server at the other end of `stream`, after `prepare`.
///
/// # Returns
///
/// `None` when this computer has no way to the address, such as to `::1` without IPv6.
fn greet<S: Read + Write>(
    stream: std::io::Result<S>,
    prepare: impl FnOnce(&S) -> std::io::Result<()>,
) -> Option<Asked> {
    // The greeting of a client: little endian, version 11.0, no authorization. A server
    // answers it, if only to refuse.
    const HELLO: [u8; 12] = [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut stream = match stream {
        Ok(stream) => stream,
        Err(err) => {
            return match err.kind() {
                ErrorKind::ConnectionRefused | ErrorKind::NotFound => Some(Asked::Refused),
                ErrorKind::TimedOut
                | ErrorKind::WouldBlock
                | ErrorKind::Interrupted
                | ErrorKind::PermissionDenied => Some(Asked::InDoubt),
                _ => None,
            };
        }
    };
    let answer = prepare(&stream)
        .and_then(|()| stream.write_all(&HELLO))
        .and_then(|()| stream.read(&mut [0; 1]));
    Some(match answer {
        Ok(1..) => Asked::Answered,
        Ok(0) | Err(_) => Asked::InDoubt,
    })
}
