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

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use ashpd::enumflags2::BitFlags;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use codemason_desk::input::{BUTTON_LEFT, in_frame, keysym_of_char, keysym_of_key};
use codemason_desk::picture::window_picture;
use codemason_types::desk::{Action, Answer, Ask, Reply, Request};
use futures::StreamExt as _;
use tokio::io::{AsyncBufReadExt as _, BufReader};

/// The session of a window.
enum Shown {
    /// It shows the window and acts in it.
    Acting(Session<RemoteDesktop>),
    /// It only shows the window: this desktop lets no program use its keyboard and
    /// pointer.
    Looking(Session<Screencast>),
}

/// One window and its session.
struct Captured {
    session: Shown,
    node: u32,
    /// Where the window began in the frame of the latest picture: the points of a click
    /// are those of that picture.
    origin: Mutex<(u32, u32)>,
    /// How large that window was: a point of a click has to be one of its points.
    size: Mutex<(u32, u32)>,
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
    /// The session portal: one session shows a window and acts in it. `None` where the
    /// desktop has none, which can still show windows.
    remote: Option<Arc<RemoteDesktop>>,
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
    let supported = portal.is_some();
    say(None, Reply::Ready { supported })?;
    let Some(portal) = portal else {
        return Ok(());
    };
    let desk = Desk {
        portal: Arc::new(portal),
        remote: remote().await.map(Arc::new),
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

/// The portal that acts, if this desktop has one with a keyboard and a pointer.
async fn remote() -> Option<RemoteDesktop> {
    let remote = RemoteDesktop::new().await.ok()?;
    let devices = remote.available_device_types().await.ok()?;
    let has_both = devices.contains(DeviceType::Keyboard) && devices.contains(DeviceType::Pointer);
    has_both.then_some(remote)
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
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::Hidden)
            .set_sources(BitFlags::from(SourceType::Window))
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        let (session, started) = if let Some(remote) = &self.remote {
            // The session that shows the window is also the one that acts in it, so it
            // is opened with the keyboard and pointer, and the desktop asks for both.
            let session = remote.create_session(Default::default()).await?;
            let devices = BitFlags::from(DeviceType::Keyboard) | DeviceType::Pointer;
            let devices = SelectDevicesOptions::default().set_devices(devices);
            remote.select_devices(&session, devices).await?;
            self.portal.select_sources(&session, options).await?;
            let started = remote.start(&session, None, Default::default()).await?;
            let streams = started.response().map(|it| it.streams().to_vec());
            (Shown::Acting(session), streams)
        } else {
            let session = self.portal.create_session(Default::default()).await?;
            self.portal.select_sources(&session, options).await?;
            let started = self
                .portal
                .start(&session, None, Default::default())
                .await?;
            let streams = started.response().map(|it| it.streams().to_vec());
            (Shown::Looking(session), streams)
        };
        let streams = match started {
            Ok(streams) => streams,
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(Reply::Cancelled),
            Err(error) => return Err(error.into()),
        };
        let node = streams
            .first()
            .context("the desktop gave no window")?
            .pipe_wire_node_id();
        let captured = Arc::new(Captured {
            session,
            node,
            origin: Mutex::default(),
            size: Mutex::default(),
        });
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
        match &captured.session {
            Shown::Acting(session) => wait_until_closed(session).await,
            Shown::Looking(session) => wait_until_closed(session).await,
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
        let options = Default::default();
        let remote = match &captured.session {
            Shown::Acting(session) => self.portal.open_pipe_wire_remote(session, options).await?,
            Shown::Looking(session) => self.portal.open_pipe_wire_remote(session, options).await?,
        };
        let node = captured.node;
        let picture = tokio::task::spawn_blocking(move || {
            crate::capture::one_frame(remote, node).and_then(|frame| window_picture(&frame))
        })
        .await??;
        let Some(picture) = picture else {
            return Ok(Reply::Empty);
        };
        *captured
            .origin
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = picture.origin;
        *captured.size.lock().unwrap_or_else(PoisonError::into_inner) = picture.size;
        Ok(Reply::Picture {
            png: STANDARD.encode(picture.png),
        })
    }

    /// End the capture of a window.
    async fn stop(&self, window: u32) -> Result<Reply> {
        let captured = self.windows().open.remove(&window);
        if let Some(captured) = captured {
            match &captured.session {
                Shown::Acting(session) => session.close().await?,
                Shown::Looking(session) => session.close().await?,
            }
        }
        Ok(Reply::Stopped)
    }

    /// Do `action` in the window, in the session that shows it.
    async fn act(&self, window: u32, action: Action) -> Result<Reply> {
        action.check().map_err(|why| anyhow!(why))?;
        ensure!(action.is_aimed(), "the action names no point of the window");
        let captured = self.windows().open.get(&window).cloned();
        let captured = captured.context("this window is not shared any more")?;
        let (Some(remote), Shown::Acting(session)) = (&self.remote, &captured.session) else {
            bail!("this desktop lets programs look at a window, but not act in it");
        };
        let origin = *captured
            .origin
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // The point is one of the picture the step decided from, so it has to be a
        // point of the window. Without this an out-of-range point is sent as it
        // stands, and where the desktop puts the pointer is then up to the compositor.
        let (width, height) = *captured.size.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((x, y)) = action.point() {
            ensure!(
                x < width && y < height,
                "the point ({x}, {y}) is outside the window, which is {width} by {height}"
            );
        }
        let action = in_frame(action, origin);
        send(remote, session, captured.node, &action).await?;
        Ok(Reply::Acted)
    }
}

/// Return when the desktop ends `session`.
async fn wait_until_closed<T: ashpd::desktop::SessionPortal + Sync>(session: &Session<T>) {
    if let Ok(mut closed) = session.receive_closed().await {
        closed.next().await;
    }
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
            point(remote, session, node, (*x, *y)).await?;
            press(remote, session, KeyState::Pressed, BUTTON_LEFT).await?;
            press(remote, session, KeyState::Released, BUTTON_LEFT).await?;
        }
        Action::At { x, y, action } => {
            if matches!(**action, Action::Scroll { .. }) {
                // The wheel needs no focus, and a click could press something.
                point(remote, session, node, (*x, *y)).await?;
            } else {
                let click = Action::Click { x: *x, y: *y };
                Box::pin(send(remote, session, node, &click)).await?;
            }
            Box::pin(send(remote, session, node, action)).await?;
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

/// Move the pointer to a point of the frame of `node`.
async fn point(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node: u32,
    (x, y): (u32, u32),
) -> Result<()> {
    let (x, y) = (f64::from(x), f64::from(y));
    remote
        .notify_pointer_motion_absolute(session, node, x, y, Default::default())
        .await?;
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
