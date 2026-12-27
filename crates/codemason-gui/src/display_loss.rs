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
//! [`Watch`] stands guard while the window runs. The first case is caught by a
//! thread-local value: the C library drops those of the calling thread first thing in
//! `exit` (glibc does; where a C library does not, the program ends as it did before).
//! The second one is caught by the panic hook of the program, which asks
//! [`end_if_lost`]. Both do what closing the window does, tell the program so
//! ([`GuiLaunchError::DisplayLost`]) and wait for it to finish.
//!
//! A panic counts as a lost display only when all of this holds, and not for what its
//! message says: it is on the thread of the window, that window is one of X11, the code
//! that runs is not the app's own ([`app_code`]), no other panic came before it, and
//! the X server does not answer any more. Everything else stays a panic.
//!
//! Dependencies: `eframe` (the kind of the display), the standard library (sockets, to
//! ask the X server) and `tokio`'s oneshot, on which the launch waits.

use std::cell::{Cell, RefCell};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::rc::Weak;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::main_thread::LaunchRequest;
use crate::{GuiLaunchError, Shell};

/// The longest the program may take to finish once the shell has done its part. It is
/// longer than the exit safety net takes to end it
/// (`codemason_app_core::app::quit::FORCE_EXIT_AFTER`).
const FINISH_WAIT: Duration = Duration::from_secs(5);

/// How long the X server may take to answer. One that is slower still counts as there.
const PROBE_WAIT: Duration = Duration::from_secs(2);

thread_local! {
    /// How many calls into the app's own code are running on this thread.
    static APP_CODE: Cell<u32> = const { Cell::new(0) };
    /// Whether a panic of this thread was judged to be a real one.
    static HAD_PANIC: Cell<bool> = const { Cell::new(false) };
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
    /// Whether the window is one of X11.
    x11: bool,
}

impl Ending {
    /// Do what closing the window does, and wait for the program to finish.
    fn run(self) {
        let shell = self.shell.upgrade();
        let mut shell = shell.as_ref().map(|shell| shell.try_borrow_mut());
        let steps = match shell.as_mut() {
            Some(Ok(shell)) => {
                shell.app_mut().quit();
                shell.exit_steps()
            }
            Some(Err(_)) => {
                tracing::warn!("the display was lost while a window was drawn; nothing is saved");
                None
            }
            None => None,
        };
        let launch = &self.launch;
        // On a thread of its own: in `exit`, some thread-local values that tokio and
        // others need are gone from this one.
        std::thread::scope(|scope| {
            let finish = std::thread::Builder::new().spawn_scoped(scope, move || {
                if let Some(steps) = steps {
                    steps.run();
                }
                launch.finish(Err(GuiLaunchError::DisplayLost));
                launch.wait_for_program(FINISH_WAIT);
            });
            match finish {
                Ok(finish) => {
                    let _ = finish.join(); // INTENTIONAL: a panic in there was reported
                }
                Err(err) => tracing::warn!(%err, "cannot save after the loss of the display"),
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

    /// Catch the loss of the display from now on.
    ///
    /// # Arguments
    ///
    /// * `shell` - the shell that the window shows.
    /// * `launch` - where to say how it has ended.
    /// * `x11` - whether the window is one of X11.
    pub fn arm(&self, shell: Weak<RefCell<Shell>>, launch: Launch, x11: bool) {
        AT_EXIT.with_borrow_mut(|at_exit| {
            at_exit.0 = Some(Ending { shell, launch, x11 });
        });
    }

    /// Stop to watch, after the window toolkit has returned.
    ///
    /// # Returns
    ///
    /// Whether the window was one of an X server that is gone.
    #[must_use]
    pub fn has_lost_display(self) -> bool {
        take_ending().is_some_and(|ending| ending.x11) && is_display_gone()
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
                at_exit.is_some_and(|it| it.0.as_ref().is_some_and(|ending| ending.x11))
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

/// Whether the X server of a display is gone: nobody takes a connection at any of its
/// addresses, or it is closed without a byte of an answer.
///
/// In doubt it is there: a name that is not understood, a server that is slow.
///
/// # Arguments
///
/// * `name` - the display as `DISPLAY` has it, such as `:0` or `localhost:10.0`.
/// * `wait` - how long the server may take for each step.
///
/// # Returns
///
/// Whether it is certain that no server answers.
#[must_use]
pub fn is_server_gone(name: &str, wait: Duration) -> bool {
    let Some((host, number)) = parse_display(name) else {
        return false;
    };
    if host.is_empty() || host == "unix" {
        return is_local_server_gone(number, wait);
    }
    let Some(port) = number.checked_add(6000) else {
        return false;
    };
    let Ok(addresses) = (host, port).to_socket_addrs() else {
        return false;
    };
    addresses.into_iter().all(|address| {
        let stream = TcpStream::connect_timeout(&address, wait).and_then(|stream| {
            stream.set_read_timeout(Some(wait))?;
            stream.set_write_timeout(Some(wait))?;
            Ok(stream)
        });
        is_silent(stream)
    })
}

/// The host and the number in the name of a display, `[protocol/][host]:number[.screen]`.
fn parse_display(name: &str) -> Option<(&str, u16)> {
    let (host, number) = name.rsplit_once(':')?;
    let host = host.rsplit_once('/').map_or(host, |(_, host)| host);
    let number = number.split_once('.').map_or(number, |(number, _)| number);
    Some((host, number.parse().ok()?))
}

/// [`is_server_gone`] for a display of this computer, which has two addresses on Linux.
#[cfg(unix)]
fn is_local_server_gone(number: u16, wait: Duration) -> bool {
    use std::os::unix::net::{SocketAddr, UnixStream};

    let path = format!("/tmp/.X11-unix/X{number}");
    let is_gone = |address: std::io::Result<SocketAddr>| {
        let stream = address.and_then(|address| {
            let stream = UnixStream::connect_addr(&address)?;
            stream.set_read_timeout(Some(wait))?;
            stream.set_write_timeout(Some(wait))?;
            Ok(stream)
        });
        is_silent(stream)
    };
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::net::SocketAddrExt;
        if !is_gone(SocketAddr::from_abstract_name(&path)) {
            return false;
        }
    }
    is_gone(SocketAddr::from_pathname(&path))
}

/// Without sockets of this kind there is no such display to lose.
#[cfg(not(unix))]
fn is_local_server_gone(_number: u16, _wait: Duration) -> bool {
    false
}

/// Whether nobody is at the other end of a connection to an X server.
fn is_silent(stream: std::io::Result<impl Read + Write>) -> bool {
    // The greeting of a client: little endian, version 11.0, no authorization. Each
    // server answers it, if only to refuse.
    const HELLO: [u8; 12] = [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let answer = stream.and_then(|mut stream| {
        stream.write_all(&HELLO)?;
        stream.read(&mut [0; 1])
    });
    match answer {
        Ok(bytes) => bytes == 0,
        Err(err) => matches!(
            err.kind(),
            ErrorKind::NotFound
                | ErrorKind::ConnectionRefused
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
        ),
    }
}
