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
use std::sync::atomic::{AtomicBool, Ordering};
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
use codemason_desk::picture::{Crop, window_png_and_crop};
use codemason_types::desk::{Action, Answer, Ask, Reply, Request};
use futures::StreamExt as _;
use tokio::io::{AsyncBufReadExt as _, BufReader};

/// One window and its capture session, and the input session that acts in it once one
/// has been opened.
struct Captured {
    session: Session<Screencast>,
    node: u32,
    /// The input session, and the stream in it that acts on the window.
    ///
    /// The stream kept here is the input session's own. The capture's stream number
    /// belongs to the ScreenCast session, and a desktop may give the same window
    /// another number in a RemoteDesktop session, so the two cannot be compared.
    input: tokio::sync::Mutex<Option<(Session<RemoteDesktop>, u32)>>,
    /// Set by [`Desk::stop`], so an action waiting for the person to choose the
    /// window does not open an input session for a capture that has ended.
    closed: AtomicBool,
    /// Where the window was in the frame the last picture was cut from, so a click
    /// at a point of that picture can be moved into the stream's coordinates.
    crop: Mutex<Option<Crop>>,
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
    /// The input portal, if this desktop has one.
    remote: Option<Arc<RemoteDesktop>>,
    windows: Arc<Mutex<Windows>>,
    /// Serialises actions across every window. The pointer and the keyboard belong to the
    /// desktop, not to a window, so two actions in flight can interleave: one moves the
    /// pointer, the other moves it elsewhere, and the first then clicks where the second
    /// left it. One at a time is what keeps an action where it was asked for.
    acting: Arc<tokio::sync::Mutex<()>>,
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
    say(
        None,
        Reply::Ready {
            supported: portal.is_some(),
        },
    )?;
    let Some(portal) = portal else {
        return Ok(());
    };
    let desk = Desk {
        portal: Arc::new(portal),
        remote: RemoteDesktop::new().await.ok().map(Arc::new),
        windows: Arc::default(),
        acting: Arc::default(),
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
        let session = self.portal.create_session(Default::default()).await?;
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::Hidden)
            .set_sources(ashpd::enumflags2::BitFlags::from(SourceType::Window))
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        self.portal.select_sources(&session, options).await?;
        let started = self
            .portal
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
        let captured = Arc::new(Captured {
            session,
            node,
            input: tokio::sync::Mutex::new(None),
            closed: AtomicBool::new(false),
            crop: Mutex::new(None),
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
        if let Ok(mut closed) = captured.session.receive_closed().await {
            closed.next().await;
        }
        // Marked before the row goes, and here as well as in `stop`: an action that is
        // waiting for the person to choose the window must learn that sharing has ended
        // however it ended, or it would adopt the input session it opened for a capture
        // that is already over.
        captured.closed.store(true, Ordering::SeqCst);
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
        let picture = tokio::task::spawn_blocking(move || {
            crate::capture::one_frame(remote, node).and_then(|frame| window_png_and_crop(&frame))
        })
        .await??;
        match picture {
            Some((png, crop)) => {
                // Kept, so a click at a point of this picture lands where the picture
                // shows it: it was cut from the frame at the crop's origin.
                *captured.crop.lock().unwrap_or_else(PoisonError::into_inner) = Some(crop);
                Ok(Reply::Picture {
                    png: STANDARD.encode(png),
                })
            }
            None => {
                // The window gave nothing this time, so the geometry of the last picture no
                // longer describes what is there: a click must not be placed by it.
                *captured.crop.lock().unwrap_or_else(PoisonError::into_inner) = None;
                Ok(Reply::Empty)
            }
        }
    }

    /// End the capture of a window.
    ///
    /// The capture is closed even when the input session cannot be: the window is out
    /// of the list by then, so a `stop` that gave up would leave the desktop sharing
    /// that window with nothing left that could end it. The first failure is the one
    /// reported.
    async fn stop(&self, window: u32) -> Result<Reply> {
        let Some(captured) = self.windows().open.remove(&window) else {
            return Ok(Reply::Stopped);
        };
        // Told before the sessions go, so an action waiting for the person to choose
        // the window learns that there is nothing left to act in.
        captured.closed.store(true, Ordering::SeqCst);
        // Taken out first, so the lock is not held while the session closes.
        let input = captured.input.lock().await.take();
        let input_error = match input {
            Some((session, _)) => session.close().await.err(),
            None => None,
        };
        let capture_error = captured.session.close().await.err();
        match input_error.or(capture_error) {
            Some(error) => Err(error.into()),
            None => Ok(Reply::Stopped),
        }
    }

    /// Do `action` in the window. The input session is opened on the first action, and
    /// the person chooses the window again for it.
    ///
    /// The session is opened without holding the input lock. The person is asked to
    /// choose the window, and that waits for their answer; a `stop` that waited behind
    /// it could neither cancel the capture nor report that it had stopped. What comes
    /// back is adopted only if the capture is still open, so an action that outlived
    /// its window is refused instead of running in a session the person has ended.
    async fn act(&self, window: u32, action: Action) -> Result<Reply> {
        action.check().map_err(|why| anyhow!(why))?;
        let captured = self.windows().open.get(&window).cloned();
        let captured = captured.context("this window is not shared any more")?;
        if captured.closed.load(Ordering::SeqCst) {
            anyhow::bail!("this window is not shared any more");
        }
        let remote = self
            .remote
            .clone()
            .context("this desktop does not let a program press keys or move the pointer")?;
        // Answered by the lock and released again, because opening the session below
        // waits for the person and that must not hold up a `stop`.
        let already_open = captured.input.lock().await.is_some();
        if !already_open {
            let opened = self.open_input(&remote).await?;
            let mut input = captured.input.lock().await;
            // Another action may have opened one meanwhile, and `stop` may have ended
            // the capture; either way this session is not the one to act in.
            if captured.closed.load(Ordering::SeqCst) || input.is_some() {
                drop(input);
                let (session, _) = opened;
                let _ = session.close().await; // INTENTIONAL: the action is refused either way
                if captured.closed.load(Ordering::SeqCst) {
                    anyhow::bail!("this window is not shared any more");
                }
            } else {
                *input = Some(opened);
            }
        }
        // One desktop action at a time from here to the send: the pointer and the keyboard
        // belong to the desktop, so two windows must not interleave a move and a click.
        // Taken only now, because asking the person to choose a window above waits for their
        // answer and must not block actions on every other window.
        let _acting = self.acting.lock().await;
        // A click is given in the picture the app drew; the stream wants a point of the
        // frame that picture was cut from.
        let action = in_stream_space(&captured, action)?;
        // Keyboard and wheel events name no window of their own, so the pointer is put on
        // the shared window before they are sent: that is the only targeting the protocol
        // offers.
        let centre = window_centre(&captured)?;
        let input = captured.input.lock().await;
        // Checked again here, under the lock: an action that was already past the check at
        // the top would otherwise send through a session that `stop`, or the desktop
        // itself, has ended since. Both set this before they close anything, so the answer
        // is final by the time it is read here.
        if captured.closed.load(Ordering::SeqCst) {
            anyhow::bail!("this window is not shared any more");
        }
        let (session, node) = input.as_ref().context("the input session is missing")?;
        send(&remote, session, *node, &action, centre).await?;
        Ok(Reply::Acted)
    }

    /// Open the input session, and the stream in it that acts on the window the person
    /// chooses.
    ///
    /// The stream returned is this session's own, not the capture's. Comparing the two
    /// would refuse the first action of every window: the capture's number comes from
    /// the ScreenCast session, and a RemoteDesktop session starts its own stream for
    /// the window it is given, which a desktop may number differently. What keeps the
    /// choice to a single window is `.set_multiple(false)` on the dialog.
    async fn open_input(&self, remote: &RemoteDesktop) -> Result<(Session<RemoteDesktop>, u32)> {
        let session = remote.create_session(Default::default()).await?;
        let devices = BitFlags::from(DeviceType::Keyboard) | DeviceType::Pointer;
        remote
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
        let started = remote
            .start(&session, None, Default::default())
            .await?
            .response();
        let selected = match started {
            Ok(selected) => selected,
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => {
                session.close().await?;
                anyhow::bail!("the window was not chosen")
            }
            Err(error) => return Err(error.into()),
        };
        let node = selected
            .streams()
            .first()
            .context("the desktop gave no window")?
            .pipe_wire_node_id();
        Ok((session, node))
    }
}

/// `action` with a click moved from the picture the app drew into the stream's
/// coordinates.
///
/// `look` cuts the picture down to the window, so a point of the picture is offset by
/// where the window sat in the frame. A click outside the picture is refused rather
/// than sent to whatever happens to lie at the frame's edge.
///
/// # Arguments
///
/// * `captured` - the window, with where its last picture sat in the frame.
/// * `action` - what to do.
///
/// # Errors
///
/// A click before any picture has been taken, or one outside the picture.
fn in_stream_space(captured: &Captured, action: Action) -> Result<Action> {
    let Action::Click { x, y } = action else {
        return Ok(action);
    };
    let crop = *captured.crop.lock().unwrap_or_else(PoisonError::into_inner);
    let crop = crop.context(
        "look at the window before clicking it, so the click lands where the picture shows it",
    )?;
    let (x, y) = crop
        .frame_point(x, y)
        .context("the click is outside the picture of the window")?;
    Ok(Action::Click { x, y })
}

/// Where the middle of the window is in the frame.
///
/// A keyboard or wheel event carries no window: the desktop sends it to whatever has
/// the focus. Putting the pointer on the window first is the only way the protocol
/// offers to say which window the input is for, so it needs to know where the window
/// is, which is what the last picture says. Without a picture there is no answer, and
/// the input is refused rather than sent to whichever program happens to be focused.
///
/// # Arguments
///
/// * `captured` - the window, with where its last picture sat in the frame.
///
/// # Errors
///
/// No picture has been taken of the window yet.
fn window_centre(captured: &Captured) -> Result<(f64, f64)> {
    let crop = *captured.crop.lock().unwrap_or_else(PoisonError::into_inner);
    let crop = crop.context(
        "look at the window before typing into it, so the input is addressed at the window the picture shows",
    )?;
    Ok((
        f64::from(crop.left) + f64::from(crop.width) / 2.0,
        f64::from(crop.top) + f64::from(crop.height) / 2.0,
    ))
}

/// Press and release what `action` asks for, in the window whose stream is `node`.
///
/// `centre` is a point of that window: the keyboard and wheel events name no window of
/// their own, so the pointer is moved there first.
async fn send(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node: u32,
    action: &Action,
    centre: (f64, f64),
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
            place(remote, session, node, centre).await?;
            for c in text.chars() {
                tap_key(remote, session, keysym_of_char(c)).await?;
            }
        }
        Action::Key { name } => {
            place(remote, session, node, centre).await?;
            let keysym = keysym_of_key(name).context("the key has no name the desktop knows")?;
            tap_key(remote, session, keysym).await?;
        }
        Action::Scroll { notches } => {
            place(remote, session, node, centre).await?;
            remote
                .notify_pointer_axis_discrete(session, Axis::Vertical, *notches, Default::default())
                .await?;
        }
    }
    Ok(())
}

/// Move the pointer to `point` of the window whose stream is `node`.
///
/// The wheel and the keyboard are sent to the focused window, so this is what puts the
/// shared window in front of them.
async fn place(
    remote: &RemoteDesktop,
    session: &Session<RemoteDesktop>,
    node: u32,
    point: (f64, f64),
) -> Result<()> {
    let (x, y) = point;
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
