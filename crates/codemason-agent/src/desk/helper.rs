//! The real capture: the program `cdmn-desk`, spoken to over its standard input
//! and output (`codemason_types::desk`).
//!
//! It is started when the person adds the first window and ends when its input is
//! closed, so it cannot outlive the app. When it ends, every window is gone.
//!
//! Dependencies: `tokio` (the process), `base64` (the pictures).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use codemason_types::desk::{Action, Answer, Ask, Reply, Request};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Notify, oneshot, watch};

/// The name of the program, which is installed beside `cdmn`.
const PROGRAM: &str = "cdmn-desk";

/// How long the program has to start, to stop a window, and to send a picture. It
/// gives up on the desktop itself after ten seconds.
const PATIENCE: Duration = Duration::from_secs(15);

/// How long the program has to end by itself before it is killed. Quitting the app
/// waits for this.
const GRACE: Duration = Duration::from_secs(1);

/// The two ends of a running program.
pub struct Lines {
    /// Takes the requests.
    pub input: Box<dyn AsyncWrite + Send + Unpin>,
    /// Gives the answers.
    pub output: Box<dyn AsyncRead + Send + Unpin>,
    /// The process, which is kept until its output ends.
    pub child: Option<Child>,
}

/// Starts the program.
type Start = Box<dyn Fn() -> Result<Lines> + Send + Sync>;

/// What the reader of the answers shares with those who ask.
#[derive(Default)]
struct Shared {
    /// Who waits for the answer to a request.
    waiting: HashMap<u64, oneshot::Sender<Reply>>,
    /// The open windows: our number, and that of the program. The program counts
    /// from one each time it starts, ours is never used again.
    open: HashMap<u32, u32>,
}

/// One run of the program.
struct Running {
    /// `None` once the run is ended.
    input: tokio::sync::Mutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    shared: Arc<Mutex<Shared>>,
    has_ended: Arc<std::sync::atomic::AtomicBool>,
    /// Closed once the run has ended, and the process with it.
    ended: watch::Receiver<()>,
    /// Has the reader let go of the process, which kills it.
    kill: Arc<Notify>,
    next: AtomicU64,
}

/// Captures through `cdmn-desk`.
pub struct Helper {
    start: Start,
    /// Held while the program starts, so that it is not started twice.
    starting: tokio::sync::Mutex<()>,
    running: Mutex<Option<Arc<Running>>>,
    last: Arc<AtomicU32>,
}

impl Default for Helper {
    /// The program beside the one that is running.
    fn default() -> Self {
        let name = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
        let beside = std::env::current_exe()
            .ok()
            .and_then(|it| it.parent().map(|dir| dir.join(&name)));
        Self::at(beside.unwrap_or_else(|| PathBuf::from(name)))
    }
}

impl Helper {
    /// The program at `path`.
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        Self::with_start(Box::new(move || start_program(&path)))
    }

    /// A program that `start` gives, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn with_start(start: Start) -> Self {
        Self {
            start,
            starting: tokio::sync::Mutex::default(),
            running: Mutex::default(),
            last: Arc::default(),
        }
    }

    /// The run that is going on, if any.
    fn current(&self) -> Option<Arc<Running>> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let current = running.as_ref().filter(|it| !it.has_ended());
        current.map(Arc::clone)
    }

    /// The run that is going on, or a new one.
    async fn started(&self) -> Result<Arc<Running>> {
        let _one_at_a_time = self.starting.lock().await;
        if let Some(running) = self.current() {
            return Ok(running);
        }
        let running = Running::begin((self.start)()?, Arc::clone(&self.last)).await?;
        *self.running.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&running));
        Ok(running)
    }

    /// The run that has `window` open, with the program's number of it.
    fn holder(&self, window: u32) -> Result<(Arc<Running>, u32)> {
        self.current()
            .and_then(|running| {
                let number = running.shared().open.get(&window).copied()?;
                Some((running, number))
            })
            .context("this window is not shared any more")
    }
}

/// Start the program at `path`.
fn start_program(path: &std::path::Path) -> Result<Lines> {
    ensure!(
        path.is_file(),
        "the program {PROGRAM} is missing at {}. It comes with the packages of codemason; in a \
         folder with the source code, build it with: cargo build -p codemason-desk",
        path.display()
    );
    let mut child = Command::new(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("{} cannot be started", path.display()))?;
    let input = child.stdin.take().context("no input")?;
    let output = child.stdout.take().context("no output")?;
    Ok(Lines {
        input: Box::new(input),
        output: Box::new(output),
        child: Some(child),
    })
}

impl Running {
    /// Read the first line, and the others from then on in a task.
    async fn begin(lines: Lines, last: Arc<AtomicU32>) -> Result<Arc<Self>> {
        let Lines {
            input,
            output,
            child,
        } = lines;
        let mut answers = BufReader::new(output).lines();
        let first = tokio::time::timeout(PATIENCE, answers.next_line())
            .await
            .map_err(|_| anyhow!("{PROGRAM} does not answer"))??
            .with_context(|| format!("{PROGRAM} ended at once"))?;
        match serde_json::from_str::<Answer>(&first).map(|it| it.reply) {
            Ok(Reply::Ready { supported: true }) => {}
            Ok(Reply::Ready { supported: false }) => {
                bail!("this desktop does not let programs capture a window")
            }
            _ => bail!("{PROGRAM} is of another version"),
        }

        let (ending, ended) = watch::channel(());
        let running = Arc::new(Self {
            input: tokio::sync::Mutex::new(Some(input)),
            shared: Arc::default(),
            has_ended: Arc::default(),
            ended,
            kill: Arc::default(),
            next: AtomicU64::new(1),
        });
        let (shared, has_ended) = (Arc::clone(&running.shared), Arc::clone(&running.has_ended));
        let kill = Arc::clone(&running.kill);
        tokio::spawn(async move {
            loop {
                let line = tokio::select! {
                    line = answers.next_line() => line,
                    () = kill.notified() => break,
                };
                let Ok(Some(line)) = line else { break };
                match serde_json::from_str::<Answer>(&line) {
                    Ok(answer) => take(&shared, &last, answer),
                    Err(error) => tracing::warn!(%error, "{PROGRAM} said something unknown"),
                }
            }
            has_ended.store(true, Ordering::SeqCst);
            // Those who wait learn it, because their senders are gone.
            *shared.lock().unwrap_or_else(PoisonError::into_inner) = Shared::default();
            // Waited for, so that nothing it still did can come later.
            if let Some(mut child) = child
                && let Err(error) = child.kill().await
            {
                tracing::warn!(%error, "{PROGRAM} could not be ended");
            }
            drop(ending);
        });
        Ok(running)
    }

    fn has_ended(&self) -> bool {
        self.has_ended.load(Ordering::SeqCst)
    }

    /// Wait until the run has ended.
    async fn wait_for_end(&self) {
        let mut ended = self.ended.clone();
        // Nothing is ever sent: this returns when the sender is gone.
        while ended.changed().await.is_ok() {}
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send `request` and wait for its answer, for `patience` at most.
    async fn ask(&self, request: Request, patience: Option<Duration>) -> Result<Reply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let line = serde_json::to_string(&Ask { id, request })? + "\n";
        let (sender, answer) = oneshot::channel();
        self.shared().waiting.insert(id, sender);
        // The reader empties the list at the end; what comes later would wait forever.
        ensure!(!self.has_ended(), "{PROGRAM} has ended");
        let asked = async {
            let mut guard = self.input.lock().await;
            let input = guard.as_mut().context("the capture was ended")?;
            input.write_all(line.as_bytes()).await?;
            input.flush().await?;
            drop(guard);
            answer.await.map_err(|_| anyhow!("{PROGRAM} has ended"))
        };
        let reply = match patience {
            Some(patience) => tokio::time::timeout(patience, asked)
                .await
                .unwrap_or_else(|_| Err(anyhow!("{PROGRAM} does not answer"))),
            None => asked.await,
        };
        self.shared().waiting.remove(&id);
        match reply? {
            Reply::Failed { reason } => Err(anyhow!(reason)),
            reply => Ok(reply),
        }
    }
}

/// Take in one answer: note which windows are open, and wake who waits.
fn take(shared: &Mutex<Shared>, last: &AtomicU32, answer: Answer) {
    let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let reply = match answer.reply {
        // Noted here and not by who asked, so that a window that is closed at once
        // is taken out again.
        Reply::Added { window } => {
            let ours = last.fetch_add(1, Ordering::Relaxed) + 1;
            shared.open.insert(ours, window);
            Reply::Added { window: ours }
        }
        Reply::Closed { window } => {
            shared.open.retain(|_, theirs| *theirs != window);
            return;
        }
        reply => reply,
    };
    if let Some(sender) = answer.id.and_then(|id| shared.waiting.remove(&id)) {
        // INTENTIONAL: who asked may have given up.
        let _ = sender.send(reply);
    }
}

#[async_trait::async_trait]
impl super::DeskCapture for Helper {
    async fn add(&self) -> Result<Option<u32>> {
        let running = self.started().await?;
        // No limit: the person is choosing.
        match running.ask(Request::Add, None).await? {
            Reply::Added { window } => Ok(Some(window)),
            Reply::Cancelled => Ok(None),
            _ => bail!("{PROGRAM} gave a wrong answer"),
        }
    }

    async fn look(&self, window: u32) -> Result<Option<Vec<u8>>> {
        let (running, number) = self.holder(window)?;
        let request = Request::Look { window: number };
        match running.ask(request, Some(PATIENCE)).await? {
            Reply::Picture { png } => Ok(Some(STANDARD.decode(png)?)),
            Reply::Empty => Ok(None),
            _ => bail!("{PROGRAM} gave a wrong answer"),
        }
    }

    async fn stop(&self, window: u32) -> Result<()> {
        let Ok((running, number)) = self.holder(window) else {
            return Ok(());
        };
        let request = Request::Stop { window: number };
        running.ask(request, Some(PATIENCE)).await?;
        running.shared().open.remove(&window);
        Ok(())
    }

    async fn act(&self, window: u32, action: &Action) -> Result<()> {
        let (running, number) = self.holder(window)?;
        let request = Request::Act {
            window: number,
            action: action.clone(),
        };
        // No answer does not mean that it stopped: what it began would go on, beside the
        // next desktop step. So the program is ended, and has ended before this returns.
        let asked = running.ask(request, None);
        let Ok(reply) = tokio::time::timeout(PATIENCE, asked).await else {
            running.kill.notify_one();
            running.wait_for_end().await;
            bail!(
                "{PROGRAM} did not finish the action and was ended. Share the windows again in DESK"
            );
        };
        match reply? {
            Reply::Acted => Ok(()),
            _ => bail!("{PROGRAM} gave a wrong answer"),
        }
    }

    fn is_open(&self, window: u32) -> bool {
        self.holder(window).is_ok()
    }

    async fn end(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(running) = running {
            running.shared().open.clear();
            // The program ends when its input is closed. Whoever still waits for an
            // answer holds the run, so dropping our reference would not do it.
            let ending = async {
                running.input.lock().await.take();
                running.wait_for_end().await;
            };
            if tokio::time::timeout(GRACE, ending).await.is_err() {
                // It hangs, and would go on capturing.
                tracing::warn!("{PROGRAM} did not end by itself; killing it");
                running.kill.notify_one();
            }
        }
    }
}
