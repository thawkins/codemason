//! Which part of the session map is shown, and where its cards are on their way
//! to a new place.
//!
//! The layout is worked out once per snapshot. The view is fitted when the map is
//! first shown, when the pane gets another size before anybody has moved the
//! view, and on request; no update moves it.
//!
//! Dependencies: `egui` and [`super::layout`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use codemason_app_core::session_map::Snapshot;
use egui::{Pos2, Rangef, Rect, Vec2};

use super::Moment;
use super::layout::{CardId, MapLayout, best_columns, lay_out};
use crate::material::{motion_time, standard_easing};

/// The zoom a person can choose. A map that does not fit at the lower end can
/// be zoomed out until it does.
const ZOOM: Rangef = Rangef { min: 0.1, max: 1.5 };

/// Room kept around the map when it is fitted.
const MARGIN: f32 = 16.0;

/// What stays between frames.
#[derive(Debug, Clone)]
pub(super) struct View {
    snapshot: Arc<Snapshot>,
    pub layout: Arc<MapLayout>,
    /// How many boxes stand side by side.
    columns: usize,
    /// The part of the map that is shown.
    pub scene: Rect,
    /// The size of the pane; `None` until it is known. A window can have none at
    /// first, and that is a size too.
    pane: Option<Vec2>,
    /// The area of the pane in which the map is shown, from its corner.
    area: Rect,
    /// Whether nobody has moved the view since it was fitted.
    pub is_fitted: bool,
    /// Whether the pane had another size in the frame before. The heights around
    /// the map follow a new width only one frame later.
    is_settling: bool,
    pub slide: Option<Slide>,
}

/// Cards and boxes on their way to a new place.
#[derive(Debug, Clone)]
pub(super) struct Slide {
    /// Where they were.
    pub cards: Arc<HashMap<CardId, Rect>>,
    pub lanes: Arc<HashMap<String, Rect>>,
    /// When they left.
    start: Instant,
}

impl Slide {
    /// How far they have come at `now`, 0 to 1.
    pub(crate) fn progress(&self, ctx: &egui::Context, now: Instant) -> f32 {
        let duration = motion_time(ctx);
        if duration <= 0.0 {
            return 1.0;
        }
        let gone = now.saturating_duration_since(self.start).as_secs_f32();
        standard_easing((gone / duration).min(1.0))
    }
}

/// The projects of `snapshot`, by id.
fn projects(snapshot: &Snapshot) -> Vec<&str> {
    snapshot.projects.iter().map(|p| p.id.as_str()).collect()
}

impl View {
    /// The view of a map that is shown for the first time.
    pub(crate) fn new(snapshot: &Arc<Snapshot>, outer: Vec2) -> Self {
        let columns = best_columns(snapshot, outer);
        Self {
            snapshot: Arc::clone(snapshot),
            layout: Arc::new(lay_out(snapshot, columns)),
            columns,
            scene: Rect::ZERO,
            pane: None,
            area: Rect::ZERO,
            is_fitted: true,
            is_settling: false,
            slide: None,
        }
    }

    /// Everything on the map, with room around it, at a zoom of 1 at most.
    fn whole(&self, outer: Vec2) -> Rect {
        let map = Rect::from_min_size(Pos2::ZERO, self.layout.size);
        // With the proportions of the area, as `place` gets the zoom from the
        // width alone.
        let size = map.size() + Vec2::splat(2.0 * MARGIN);
        let scale = (size / outer).max_elem().max(1.0);
        Rect::from_center_size(map.center(), outer * scale)
    }

    /// Takes over a new `snapshot`. The view stays where it is; the cards slide.
    pub(crate) fn follow(
        &mut self,
        snapshot: &Arc<Snapshot>,
        ctx: &egui::Context,
        moment: &Moment,
    ) {
        if Arc::ptr_eq(&self.snapshot, snapshot) {
            return;
        }
        if projects(&self.snapshot) != projects(snapshot) {
            self.columns = best_columns(snapshot, self.area.size());
        }
        self.snapshot = Arc::clone(snapshot);
        let layout = lay_out(snapshot, self.columns);
        self.replace(layout, ctx, moment);
    }

    /// Shows `layout` from now on.
    fn replace(&mut self, layout: MapLayout, ctx: &egui::Context, moment: &Moment) {
        let is_moved = layout.cards != self.layout.cards || layout.lanes != self.layout.lanes;
        if is_moved && moment.has_motion {
            let far = self.slide.as_ref().map(|s| s.progress(ctx, moment.now));
            let at = |now, before: Option<&Rect>| between(before, now, far.unwrap_or(1.0));
            let slide = self.slide.as_ref();
            let cards = (self.layout.cards.iter())
                .map(|(id, rect)| (id.clone(), at(*rect, slide.and_then(|s| s.cards.get(id)))));
            let lanes = self.layout.lanes.iter().map(|lane| {
                let before = slide.and_then(|s| s.lanes.get(&lane.project));
                (lane.project.clone(), at(lane.rect, before))
            });
            self.slide = Some(Slide {
                cards: Arc::new(cards.collect()),
                lanes: Arc::new(lanes.collect()),
                start: moment.now,
            });
        }
        self.layout = Arc::new(layout);
    }

    /// Sees to it that the map is shown in `area`, a part of `pane`. Only a new
    /// size of the pane, or the person with `fit`, changes what a view that
    /// nobody has moved shows: where the text around the map takes more or less
    /// room, the map stays where it is on the screen.
    pub(crate) fn place(
        &mut self,
        ctx: &egui::Context,
        pane: Rect,
        area: Rect,
        moment: &Moment,
        fit: bool,
    ) {
        let area = Rect::from_min_size(
            (area.min - pane.min).to_pos2(),
            area.size().max(Vec2::splat(1.0)),
        );
        let is_resized = self.pane != Some(pane.size());
        if fit || (self.is_fitted && (is_resized || (self.is_settling && self.area != area))) {
            self.fit(area.size(), ctx, moment);
        } else if self.area != area {
            let scale = self.scene.width() / self.area.width();
            let size = area.size() * scale;
            self.scene = if is_resized {
                Rect::from_center_size(self.scene.center(), size)
            } else {
                let shift = (area.min - self.area.min) * scale;
                Rect::from_min_size(self.scene.min + shift, size)
            };
        }
        if is_resized {
            ctx.request_repaint();
        }
        self.is_settling = is_resized;
        self.pane = Some(pane.size());
        self.area = area;
    }

    /// The zoom a person can choose now, with the present one.
    pub(crate) fn zoom_range(&self) -> Rangef {
        let outer = self.area.size();
        let fitting = (outer / self.whole(outer).size()).min_elem();
        let present = outer.x / self.scene.width();
        Rangef::new(ZOOM.min.min(fitting).min(present), ZOOM.max)
    }

    /// Shows the whole map in an area of size `outer`.
    fn fit(&mut self, outer: Vec2, ctx: &egui::Context, moment: &Moment) {
        let columns = best_columns(&self.snapshot, outer);
        if columns != self.columns {
            self.columns = columns;
            let layout = lay_out(&self.snapshot, columns);
            self.replace(layout, ctx, moment);
        }
        self.scene = self.whole(outer);
        self.is_fitted = true;
    }
}

/// The place `progress` of the way from `from` to `to`; `to` without a `from`.
pub(super) fn between(from: Option<&Rect>, to: Rect, progress: f32) -> Rect {
    from.map_or(to, |from| from.lerp_towards(&to, progress))
}
