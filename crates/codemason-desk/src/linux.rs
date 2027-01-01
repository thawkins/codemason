//! The conversation with the app, and the capture sessions of the desktop.
//!
//! Each window has a session of its own, because the desktop ends a session as a
//! whole and the person can stop one window. A session stays open until then; only
//! that keeps a capture going when the title of the window changes. The permission
//! is not stored, so nothing is captured after a restart.
//!
//! Dependencies: `ashpd` (the desktop's portal), `tokio`, [`crate::capture`].

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use ashpd::enumflags2::BitFlags;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use codemason_desk::input::{BUTTON_LEFT, keysym_of_char, keysym_of_key};
use codemason_desk::picture::window_png;
use codemason_types::desk::{Action, Answer, Ask, Reply, Request};
use futures::StreamExt as _;
use tokio::io::{AsyncBufReadExt as _, BufReader};

/// One window and the session that shows it and acts in it.
struct Captured {
    session: Session<RemoteDesktop>,
    node: u32,
}

/// The open captures.
#[derive(Default)]
struct Windows {
    open: HashMap<u32, Arc<Captured>>,
    last: u32,
}

/// What every request needs.
#[derive(Clone)]
struct Desk {
    portal: Arc<Screencast>,
    /// The session portal: one session shows a window and acts in it.
    remote: Arc<RemoteDesktop>,
    windows: Arc<Mutex<Windows>>,
}

/// Speak with the app until its end.
///
/// # Errors
///
/// Standard input or output cannot be used.
pub fn run() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve());
    // Standard input is read on a thread that can still wait for a line.
    runtime.shutdown_background();
    result
}

/// Answer each line of standard input.
async fn serve() -> Result<()> {
    let portal = portal().await;
    // Looking and acting both need the session portal, which a desktop with window
    // capture has too; without it the window cannot be shared at all.
    let remote = RemoteDesktop::new().await.ok();
    let supported = portal.is_some() && remote.is_some();
    say(None, Reply::Ready { supported })?;
    let (Some(portal), Some(remote)) = (portal, remote) else {
        return Ok(());
    };
    let desk = Desk {
        portal: Arc::new(portal),
        remote: Arc::new(remote),
        windows: Arc::default(),
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        match serde_json::from_str::<Ask>(&line) {
            // Each on its own: the choice of a window waits for the person.
            Ok(ask) => drop(tokio::spawn(answer(desk.clone(), ask))),
            Err(error) => say(None, failed(&anyhow!("not a request: {error}")))?,
        }
    }
    Ok(())
}

/// The portal, if this desktop has one that captures windows.
async fn portal() -> Option<Screencast> {
    let portal = Screencast::new().await.ok()?;
    let sources = portal.available_source_types().await.ok()?;
    sources.contains(SourceType::Window).then_some(portal)
}

/// Carry out `ask` and say what came of it.
async fn answer(desk: Desk, ask: Ask) {
    let reply = match ask.request {
        Request::Add => desk.add().await,
        Request::Look { window } => desk.look(window).await,
        Request::Stop { window } => desk.stop(window).await,
        Request::Act { window, action } => desk.act(window, action).await,
    };
    // Without the app there is nobody to tell; the end of input ends the program.
    let _ = say(Some(ask.id), reply.unwrap_or_else(|error| failed(&error))); // INTENTIONAL: see above
}

/// Write one line to the app.
fn say(id: Option<u64>, reply: Reply) -> Result<()> {
    let line = serde_json::to_string(&Answer { id, reply })?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

/// The reply for `error`.
fn failed(error: &anyhow::Error) -> Reply {
    Reply::Failed {
        reason: format!("{error:#}"),
    }
}

impl Desk {
    /// The open captures, also after a panic of another request.
    fn windows(&self) -> std::sync::MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Let the person choose a window in the desktop's dialog.
    async fn add(&self) -> Result<Reply> {
        // The session that shows the window is also the one that acts in it, so it is
        // opened with the keyboard and pointer, and the desktop asks for both.
        let session = self.remote.create_session(Default::default()).await?;
        let devices = BitFlags::from(DeviceType::Keyboard) | DeviceType::Pointer;
        self.remote
            .select_devices(
                &session,
                SelectDevicesOptions::default().set_devices(devices),
            )
            .await?;
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::Hidden)
            .set_sources(BitFlags::from(SourceType::Window))
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        self.portal.select_sources(&session, options).await?;
        let started = self
            .remote
            .start(&session, None, Default::default())
            .await?
            .response();
        let streams = match started {
            Ok(streams) => streams,
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(Reply::Cancelled),
            Err(error) => return Err(error.into()),
        };
        let node = streams
            .streams()
            .first()
            .context("the desktop gave no window")?
            .pipe_wire_node_id();
        let captured = Arc::new(Captured { session, node });
        let window = {
            let mut windows = self.windows();
            windows.last += 1;
            let window = windows.last;
            windows.open.insert(window, Arc::clone(&captured));
            window
        };
        tokio::spawn(self.clone().tell_when_closed(window, captured));
        Ok(Reply::Added { window })
    }

    /// Say it when the desktop ends the capture, as when the window is closed.
    async fn tell_when_closed(self, window: u32, captured: Arc<Captured>) {
        if let Ok(mut closed) = captured.session.receive_closed().await {
            closed.next().await;
        }
        // One that was stopped is not in the list any more.
        let was_open = self.windows().open.remove(&window).is_some();
        if was_open {
            let _ = say(None, Reply::Closed { window }); // INTENTIONAL: as in `answer`
        }
    }

    /// A picture of the window as it is now.
    async fn look(&self, window: u32) -> Result<Reply> {
        let captured = self.windows().open.get(&window).cloned();
        let captured = captured.context("this window is not shared any more")?;
        let remote = self
            .portal
            .open_pipe_wire_remote(&captured.session, Default::default())
            .await?;
        let node = captured.node;
        let png = tokio::task::spawn_blocking(move || {
            crate::capture::one_frame(remote, node).and_then(|frame| window_png(&frame))
        })
        .await??;
        Ok(png.map_or(Reply::Empty, |png| Reply::Picture {
            png: STANDARD.encode(png),
        }))
    }

    /// End the capture of a window.
    async fn stop(&self, window: u32) -> Result<Reply> {
        let captured = self.windows().open.remove(&window);
        if let Some(captured) = captured {
            captured.session.close().await?;
        }
        Ok(Reply::Stopped)
    }

    /// Do `action` in the window, in the session that shows it.
    async fn act(&self, window: u32, action: Action) -> Result<Reply> {
        action.check().map_err(|why| anyhow!(why))?;
        let captured = self.windows().open.get(&window).cloned();
        let captured = captured.context("this window is not shared any more")?;
        // A click is the one action with a position, and it is the only one that
        // can land outside the window: the protocol's point is in the window's own
        // pixels, while the portal's pointer is absolute in the stream's frame,
        // which is the size of the screen on some desktops. Check the point
        // against the window the picture shows, then move it by that window's
        // origin, so a model cannot click whatever sits around the shared window.
        let action = match action {
            Action::Click { x, y } => {
                let (left, top, width, height) = window_rect(&self.portal, &captured).await?;
                if x >= width || y >= height {
                    return Err(anyhow!(
                        "the click at {x},{y} is outside the shared window, which is {width} by \
                         {height} pixels"
                    ));
                }
                Action::Click {
                    x: x + left,
                    y: y + top,
                }
            }
            other => other,
        };
        send(&self.remote, &captured.session, captured.node, &action).await?;
        Ok(Reply::Acted)
    }
}

/// Where the captured window is in its stream's frame: left, top, width, height.
///
/// A frame is received to learn it: the portal reports a stream's node, not the
/// window's place in it, and the window can be moved or resized after it was
/// shared.
///
/// # Arguments
///
/// * `portal` - the portal that opens the capture's connection.
/// * `captured` - the window to measure.
///
/// # Errors
///
/// The connection or the frame cannot be read, or the frame holds no window.
async fn window_rect(portal: &Screencast, captured: &Captured) -> Result<(u32, u32, u32, u32)> {
    let remote = portal
        .open_pipe_wire_remote(&captured.session, Default::default())
        .await?;
    let node = captured.node;
    let frame =
        tokio::task::spawn_blocking(move || crate::capture::one_frame(remote, node)).await??;
    codemason_desk::picture::window_rect(&frame)?.context("the shared window is not in its picture")
}

/// Press and release what `action` asks for, in the window whose stream is `node`.
async fn send(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node: u32,
    action: &Action,
) -> Result<()> {
    match action {
        Action::Click { x, y } => {
            let (x, y) = (f64::from(*x), f64::from(*y));
            remote
                .notify_pointer_motion_absolute(session, node, x, y, Default::default())
                .await?;
            press(remote, session, KeyState::Pressed, BUTTON_LEFT).await?;
            press(remote, session, KeyState::Released, BUTTON_LEFT).await?;
        }
        Action::Type { text } => {
            for c in text.chars() {
                tap_key(remote, session, keysym_of_char(c)).await?;
            }
        }
        Action::Key { name } => {
            let keysym = keysym_of_key(name).context("the key has no name the desktop knows")?;
            tap_key(remote, session, keysym).await?;
        }
        Action::Scroll { notches } => {
            remote
                .notify_pointer_axis_discrete(session, Axis::Vertical, *notches, Default::default())
                .await?;
        }
    }
    Ok(())
}

/// Press and release one key.
async fn tap_key(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    keysym: i32,
) -> Result<()> {
    remote
        .notify_keyboard_keysym(session, keysym, KeyState::Pressed, Default::default())
        .await?;
    remote
        .notify_keyboard_keysym(session, keysym, KeyState::Released, Default::default())
        .await?;
    Ok(())
}

/// Press or release one pointer button.
async fn press(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    state: KeyState,
    button: i32,
) -> Result<()> {
    remote
        .notify_pointer_button(session, button, state, Default::default())
        .await?;
    Ok(())
}
