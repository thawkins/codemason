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
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use codemason_desk::picture::window_png;
use codemason_types::desk::{Answer, Ask, Reply, Request};
use futures::StreamExt as _;
use tokio::io::{AsyncBufReadExt as _, BufReader};

/// One window and its capture session.
struct Captured {
    session: Session<Screencast>,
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
}
