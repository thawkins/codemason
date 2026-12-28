//! Separate windows for tests: draws every other viewport with an input and an
//! output of its own, as eframe does, but without opening or painting anything.
//! An immediate viewport is drawn with its parent, a deferred one by
//! [`FakeWindows::draw_waiting`].
//!
//! `egui_kittest` embeds a viewport in the main window by default, where it
//! shares the main window's input, focus and accessibility tree. With
//! [`FakeWindows`] a test can press, type and look in one window at a time.
//!
//! Dependencies: `egui` (the immediate viewport renderer and a plugin that
//! sees every pass's output) and `egui_kittest` (queries on a window's tree).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::accesskit::Role;
use egui::mutex::Mutex;
use egui::{
    DroppedFileHandle, Event, OrderedViewportIdMap, RawInput, ViewportCommand, ViewportId,
    ViewportInfo,
};
use egui_kittest::Node;
use egui_kittest::kittest::{Queryable, State as Tree};

/// The size of a window whose builder gives none.
const DEFAULT_SIZE: egui::Vec2 = egui::Vec2::new(800.0, 600.0);

/// A file as the desktop drops it on a window.
#[derive(Debug)]
struct FakeFile(PathBuf);

impl egui::DroppedFile for FakeFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|err| err.to_string())
    }
}

/// The files at `paths`, for the input of a window.
pub fn dropped(paths: &[&Path]) -> Vec<DroppedFileHandle> {
    let files = paths.iter().map(|path| FakeFile(path.to_path_buf()));
    files
        .map(|file| Arc::new(file) as DroppedFileHandle)
        .collect()
}

/// Draws every other viewport as a window of its own, with its own input.
///
/// The immediate ones are drawn while the harness draws the main window, so
/// whatever is queued for them is seen in the harness's next step. The renderer belongs to
/// the thread: install one `FakeWindows` per test.
pub struct FakeWindows {
    /// Never locked while a window's ui runs, which may ask for another
    /// window.
    windows: Arc<Mutex<Windows>>,
    waits: Waits,
}

/// In how many seconds a window has asked to be drawn. egui knows only that it has
/// asked. Apart from the windows, because egui tells it while it is locked.
type Waits = Arc<Mutex<OrderedViewportIdMap<f64>>>;

/// The windows, and what was sent to them.
#[derive(Default)]
struct Windows {
    open: OrderedViewportIdMap<Window>,
    /// Commands that no test has taken yet. Kept apart from the windows,
    /// because the main window gets some too.
    commands: OrderedViewportIdMap<Vec<ViewportCommand>>,
    /// The windows that draw themselves, as egui described them last.
    deferred: OrderedViewportIdMap<Deferred>,
    /// The time, if it has gone on since the last frame of the main window.
    time: Option<f64>,
}

/// A window that draws itself.
#[derive(Clone)]
struct Deferred {
    parent: ViewportId,
    builder: egui::ViewportBuilder,
    draw: Arc<egui::DeferredViewportUiCallback>,
}

/// One open window.
struct Window {
    /// What the window's next input says about it.
    info: ViewportInfo,
    /// Where its builder puts it on the screen.
    position: Option<egui::Pos2>,
    /// The events of its next input.
    events: Vec<Event>,
    /// The files that its next input says were dropped on it.
    dropped: Vec<DroppedFileHandle>,
    /// What was drawn last; `None` until it is drawn for the first time.
    drawn: Option<Drawn>,
    /// How often it was drawn.
    frames: usize,
}

/// What a window's last frame gave.
struct Drawn {
    /// Its accessibility tree.
    tree: Tree,
    pixels_per_point: f32,
    /// How long the window can wait for its next frame.
    repaint_delay: std::time::Duration,
}

impl Window {
    /// A window that has just opened. It has the focus, as on a desktop.
    fn new() -> Self {
        Self {
            info: ViewportInfo {
                focused: Some(true),
                ..ViewportInfo::default()
            },
            position: None,
            events: Vec::new(),
            dropped: Vec::new(),
            drawn: None,
            frames: 0,
        }
    }
}

/// Records the commands of every pass, and forgets the windows that egui
/// dropped because they were not shown any more.
struct OutputRecorder(Arc<Mutex<Windows>>, Waits);

impl egui::plugin::Plugin for OutputRecorder {
    fn debug_name(&self) -> &'static str {
        "codemason_fake_windows"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if ctx.viewport_id() == ViewportId::ROOT {
            // The harness draws the main window without a request.
            let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
            let mut waits = self.1.lock();
            waits.insert(ViewportId::ROOT, delay.as_secs_f64());
        }
        let mut windows = self.0.lock();
        // A window's own commands come with its pass, those sent to it from
        // the main window with the main window's pass.
        for (id, viewport) in &output.viewport_output {
            let commands = viewport.commands.iter().cloned();
            windows.commands.entry(*id).or_default().extend(commands);
        }
        windows
            .open
            .retain(|id, _| output.viewport_output.contains_key(id));
        let deferred = output.viewport_output.iter().filter_map(|(id, viewport)| {
            let deferred = Deferred {
                parent: viewport.parent,
                builder: viewport.builder.clone(),
                draw: viewport.viewport_ui_cb.clone()?,
            };
            Some((*id, deferred))
        });
        windows.deferred = deferred.collect();
    }
}

impl FakeWindows {
    /// Show the immediate viewports of `ctx` as separate windows from its next
    /// frame on.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the harness's context: `harness.ctx`, or the one given to
    ///   `HarnessBuilder::with_context_setup`.
    pub fn install(ctx: &egui::Context) -> Self {
        let windows = Arc::new(Mutex::new(Windows::default()));
        assert!(
            ctx.with_plugin::<OutputRecorder, _>(|_| ()).is_none(),
            "FakeWindows is already installed on this context"
        );
        let waits = Waits::default();
        ctx.add_plugin(OutputRecorder(windows.clone(), waits.clone()));
        let asked = waits.clone();
        ctx.set_request_repaint_callback(move |request| {
            let delay = request.delay.as_secs_f64();
            let mut asked = asked.lock();
            let wait = asked.entry(request.viewport_id).or_insert(delay);
            *wait = wait.min(delay);
        });
        ctx.set_embed_viewports(false);
        let renderer = windows.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            draw(&renderer, ctx, viewport);
        });
        Self { windows, waits }
    }

    /// Whether window `id` has asked for a frame by now, which it gets.
    fn take_due(&self, id: ViewportId) -> bool {
        let mut waits = self.waits.lock();
        let is_due = waits.get(&id).is_some_and(|wait| *wait <= 1e-6);
        if is_due {
            waits.remove(&id);
        }
        is_due
    }

    /// Draw the deferred windows that wait for a frame `seconds` after the last
    /// call: those that have just opened, have input or have asked for it by then.
    /// eframe draws no others.
    pub fn draw_waiting(&self, ctx: &egui::Context, seconds: f64) {
        for wait in self.waits.lock().values_mut() {
            *wait -= seconds;
        }
        self.draw_due(ctx);
    }

    /// Draw the windows that wait for a frame now.
    fn draw_due(&self, ctx: &egui::Context) {
        let deferred = self.windows.lock().deferred.clone();
        for (id, window) in deferred {
            let is_waiting = {
                let windows = self.windows.lock();
                let has_input = windows.open.get(&id).is_none_or(|window| {
                    !window.events.is_empty()
                        || !window.info.events.is_empty()
                        || !window.dropped.is_empty()
                });
                let is_open = windows.deferred.contains_key(&id);
                let is_due = self.take_due(id);
                is_open && (has_input || is_due)
            };
            if !is_waiting {
                continue;
            }
            let ids = egui::ViewportIdPair {
                this: id,
                parent: window.parent,
            };
            let input = next_input(&mut self.windows.lock(), ctx, ids, &window.builder);
            let output = ctx.run_ui(input, |ui| (window.draw)(ui));
            keep(&mut self.windows.lock(), id, output);
        }
    }

    /// Let `seconds` pass without a frame of the main window, as while a desktop
    /// does not draw it. eframe still runs `logic` if the window has asked for a
    /// frame, and the windows that draw themselves go on.
    pub fn step_without_main(
        &self,
        ctx: &egui::Context,
        seconds: f64,
        logic: impl FnOnce(&egui::Context),
    ) {
        self.step_hidden(ctx, seconds, logic);
        self.draw_due(ctx);
    }

    /// Let `seconds` pass without a frame of any window, as while all are minimized.
    /// eframe still runs `logic` if the main window has asked for a frame.
    ///
    /// Returns whether it ran.
    pub fn step_hidden(
        &self,
        ctx: &egui::Context,
        seconds: f64,
        logic: impl FnOnce(&egui::Context),
    ) -> bool {
        let main = ctx.input_for(ViewportId::ROOT, |i| (i.time, i.raw.clone()));
        {
            let mut windows = self.windows.lock();
            windows.time = Some(windows.time.unwrap_or(main.0) + seconds);
        }
        for wait in self.waits.lock().values_mut() {
            *wait -= seconds;
        }
        let is_due = self.take_due(ViewportId::ROOT);
        if is_due {
            let output = ctx.run_logic(&main.1, logic);
            let mut windows = self.windows.lock();
            for (id, commands) in output.viewport_commands {
                windows.commands.entry(id).or_default().extend(commands);
            }
        }
        is_due
    }

    /// The windows that the last frame of the main window drew.
    pub fn open(&self) -> Vec<ViewportId> {
        self.windows.lock().open.keys().copied().collect()
    }

    /// What draws the deferred window `id`, for a picture of it.
    #[allow(dead_code)]
    pub fn drawing(&self, id: ViewportId) -> Arc<egui::DeferredViewportUiCallback> {
        let windows = self.windows.lock();
        Arc::clone(&windows.deferred.get(&id).expect("the window is open").draw)
    }

    /// The title that window `id` was last drawn with.
    #[track_caller]
    pub fn title(&self, id: ViewportId) -> String {
        self.with(id, |window| window.info.title.clone())
            .unwrap_or_default()
    }

    /// Where window `id` was last asked to be on the screen.
    #[track_caller]
    pub fn position(&self, id: ViewportId) -> Option<egui::Pos2> {
        self.with(id, |window| window.position)
    }

    /// Put `event` in the next input of window `id`. Everything pushed before
    /// the harness steps arrives in one frame.
    #[track_caller]
    pub fn push(&self, id: ViewportId, event: Event) {
        self.with(id, |window| window.events.push(event));
    }

    /// Drop the files at `paths` on window `id`, in one go.
    #[track_caller]
    pub fn drop_files(&self, id: ViewportId, paths: &[&Path]) {
        self.with(id, |window| window.dropped.extend(dropped(paths)));
    }

    /// Press and release the primary button in the middle of the one node with
    /// `label` in window `id`.
    #[track_caller]
    pub fn click(&self, id: ViewportId, label: &str) {
        self.with(id, |window| {
            let queue = Mutex::default();
            window.root(&queue).get_by_label(label).click();
            window.events.append(&mut queue.lock());
        });
    }

    /// [`Self::click`] on the one node that also has this role.
    #[track_caller]
    pub fn click_role(&self, id: ViewportId, role: Role, label: &str) {
        self.with(id, |window| {
            let queue = Mutex::default();
            let root = window.root(&queue);
            root.get_by_role_and_label(role, label).click();
            window.events.append(&mut queue.lock());
        });
    }

    /// Press and release the secondary button in the middle of the first node in
    /// window `id` whose label is `wanted`.
    #[track_caller]
    pub fn right_click(&self, id: ViewportId, wanted: impl Fn(&str) -> bool + 'static) {
        self.with(id, |window| {
            let queue = Mutex::default();
            {
                let root = window.root(&queue);
                let mut nodes = root.query_all_by(move |node| {
                    let label = node.label();
                    label.is_some_and(|label| wanted(&label))
                });
                nodes.next().expect("such a node").click_secondary();
            }
            window.events.append(&mut queue.lock());
        });
    }

    /// Whether window `id` shows a node with `label`.
    #[track_caller]
    pub fn has_label(&self, id: ViewportId, label: &str) -> bool {
        self.with(id, |window| {
            let queue = Mutex::default();
            let found = window.root(&queue).query_all_by_label(label).next();
            found.is_some()
        })
    }

    /// Whether window `id` shows a node with this role and `label`.
    #[track_caller]
    pub fn has_role(&self, id: ViewportId, role: Role, label: &str) -> bool {
        self.with(id, |window| {
            let queue = Mutex::default();
            let root = window.root(&queue);
            root.query_by_role_and_label(role, label).is_some()
        })
    }

    /// Whether window `id` shows a node with `part` in its label.
    #[track_caller]
    pub fn has_label_with(&self, id: ViewportId, part: &str) -> bool {
        self.with(id, |window| {
            let queue = Mutex::default();
            let found = window.root(&queue).query_all_by_label_contains(part).next();
            found.is_some()
        })
    }

    /// Whether the one node with `label` in window `id` has that window's
    /// keyboard focus.
    #[track_caller]
    pub fn is_focused(&self, id: ViewportId, label: &str) -> bool {
        self.with(id, |window| {
            let queue = Mutex::default();
            window.root(&queue).get_by_label(label).is_focused()
        })
    }

    /// [`Self::is_focused`] of the one node with this role and label.
    #[track_caller]
    pub fn is_role_focused(&self, id: ViewportId, role: Role, label: &str) -> bool {
        self.with(id, |window| {
            let queue = Mutex::default();
            let root = window.root(&queue);
            root.get_by_role_and_label(role, label).is_focused()
        })
    }

    /// What the one node with this role and label in window `id` holds.
    #[track_caller]
    pub fn value(&self, id: ViewportId, role: Role, label: &str) -> Option<String> {
        self.with(id, |window| {
            let queue = Mutex::default();
            let root = window.root(&queue);
            root.get_by_role_and_label(role, label).value()
        })
    }

    /// The rectangle of the one node with this role and label in window `id`.
    #[track_caller]
    pub fn rect(&self, id: ViewportId, role: Role, label: &str) -> egui::Rect {
        self.with(id, |window| {
            let queue = Mutex::default();
            window
                .root(&queue)
                .get_by_role_and_label(role, label)
                .rect()
        })
    }

    /// How long window `id` can wait for its next frame, as its last one said.
    #[track_caller]
    pub fn repaint_delay(&self, id: ViewportId) -> std::time::Duration {
        self.with(id, |window| {
            window
                .drawn
                .as_ref()
                .expect("the window was drawn")
                .repaint_delay
        })
    }

    /// How often window `id` was drawn since it was opened.
    #[track_caller]
    pub fn frames(&self, id: ViewportId) -> usize {
        self.with(id, |window| window.frames)
    }

    /// Press the close button of window `id`: its next input has
    /// [`egui::ViewportEvent::Close`].
    #[track_caller]
    pub fn ask_to_close(&self, id: ViewportId) {
        self.with(id, |window| {
            window.info.events.push(egui::ViewportEvent::Close);
        });
    }

    /// Give window `id` the focus of the desktop, or take it away. The other
    /// windows are left as they are.
    #[track_caller]
    pub fn set_focused(&self, id: ViewportId, focused: bool) {
        self.with(id, |window| {
            window.info.focused = Some(focused);
            window.events.push(Event::WindowFocused(focused));
        });
    }

    /// Take the commands sent to window `id` so far, in order;
    /// [`ViewportId::ROOT`] is the main window. egui sends some of its own,
    /// such as `SetTheme`.
    pub fn commands(&self, id: ViewportId) -> Vec<ViewportCommand> {
        let mut windows = self.windows.lock();
        windows.commands.remove(&id).unwrap_or_default()
    }

    /// Run `f` on window `id`, which must be open.
    #[track_caller]
    fn with<R>(&self, id: ViewportId, f: impl FnOnce(&mut Window) -> R) -> R {
        let mut windows = self.windows.lock();
        let Some(window) = windows.open.get_mut(&id) else {
            panic!("window {id:?} is not open");
        };
        f(window)
    }
}

impl Window {
    /// The root of what was drawn; what is done to its nodes goes to `queue`.
    fn root<'a>(&'a self, queue: &'a egui_kittest::EventQueue) -> Node<'a> {
        let drawn = self.drawn.as_ref().expect("the window was drawn");
        Node::new(drawn.tree.root(), queue, drawn.pixels_per_point)
    }
}

/// Draw one viewport, as `render_immediate_viewport` of eframe does.
fn draw(windows: &Mutex<Windows>, ctx: &egui::Context, mut viewport: egui::ImmediateViewport<'_>) {
    let ids = viewport.ids;
    let input = next_input(&mut windows.lock(), ctx, ids, &viewport.builder);
    let output = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
    // An immediate viewport is only drawn with its parent, so eframe paints the
    // parent when the viewport asks for a frame.
    let repaint_delay = output.viewport_output[&ids.this].repaint_delay;
    if repaint_delay.is_zero() {
        ctx.request_repaint_of(ids.parent);
    }

    keep(&mut windows.lock(), ids.this, output);
}

/// Keep what window `id` has just drawn.
fn keep(windows: &mut Windows, id: ViewportId, mut output: egui::FullOutput) {
    // Nothing is painted here.
    output.textures_delta.clear();
    let repaint_delay = output.viewport_output[&id].repaint_delay;
    let update = output.platform_output.accesskit_update.take();
    let update = update.expect("the harness enables AccessKit");
    let window = windows.open.get_mut(&id);
    let window = window.expect("egui keeps a viewport that is being drawn");
    window.frames += 1;
    match &mut window.drawn {
        Some(drawn) => {
            drawn.tree.update(update);
            drawn.pixels_per_point = output.pixels_per_point;
            drawn.repaint_delay = repaint_delay;
        }
        None => {
            window.drawn = Some(Drawn {
                tree: Tree::new(update),
                pixels_per_point: output.pixels_per_point,
                repaint_delay,
            });
        }
    }
}

/// The input for the next frame of a window, which opens if it is new.
fn next_input(
    windows: &mut Windows,
    ctx: &egui::Context,
    ids: egui::ViewportIdPair,
    builder: &egui::ViewportBuilder,
) -> RawInput {
    // All windows have one clock and are on one screen.
    let (time, predicted_dt, main) = ctx.input_for(ViewportId::ROOT, |i| {
        (i.time, i.predicted_dt, i.raw.viewport().clone())
    });
    let time = windows.time.map_or(time, |it| it.max(time));
    let window = windows.open.entry(ids.this).or_insert_with(Window::new);
    window.info.parent = Some(ids.parent);
    window.info.title.clone_from(&builder.title);
    window.position = builder.position;
    window.info.native_pixels_per_point = main.native_pixels_per_point;
    let events = std::mem::take(&mut window.events);
    let dropped_files = std::mem::take(&mut window.dropped);
    let focused = window.info.focused.unwrap_or_default();

    let mut viewports: egui::ViewportIdMap<ViewportInfo> = windows
        .open
        .iter()
        .map(|(id, window)| (*id, window.info.clone()))
        .collect();
    viewports.insert(ViewportId::ROOT, main);
    if let Some(window) = windows.open.get_mut(&ids.this) {
        // They are in this input.
        window.info.events.clear();
    }
    RawInput {
        viewport_id: ids.this,
        viewports,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            builder.inner_size.unwrap_or(DEFAULT_SIZE),
        )),
        time: Some(time),
        predicted_dt,
        events,
        dropped_files,
        focused,
        ..RawInput::default()
    }
}
