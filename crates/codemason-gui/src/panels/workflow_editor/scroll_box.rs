//! A box of the workflow editor whose content is scrolled with the wheel and, as a
//! stop for Tab, with the keyboard.
//!
//! Dependencies: `egui`, and [`crate::material`] for the focus ring.

use egui::{
    CornerRadius, Event, EventFilter, FocusDirection, Id, Key, Modifiers, Response, Role,
    ScrollArea, Sense, WidgetInfo,
};

use super::super::workflow_tab::keyboard::takes_keyboard;
use crate::material::paint_focus_ring;
use crate::metrics::radius;
use crate::palette::Palette;

/// How far an arrow key scrolls.
const SCROLL_LINE: f32 = 20.0;

/// How much of what is in sight Page Up and Page Down scroll.
const SCROLL_PAGE: f32 = 0.8;

/// The height below which egui does not scroll by itself.
const LEAST_HEIGHT: f32 = 64.0;

/// A box that is as high as its content, up to a limit.
pub(super) struct ScrollBox<'a> {
    /// The id of its stop for Tab, and of where it is scrolled to.
    pub(super) id: Id,
    /// Its accessible name.
    pub(super) label: &'a str,
    /// The most height of it.
    pub(super) max_height: f32,
    /// Whether it is a stop for Tab also while all of it is in sight.
    pub(super) is_always_stop: bool,
}

impl ScrollBox<'_> {
    /// Draw the box over the available width.
    ///
    /// Returns the response of its stop for Tab, if it is one.
    pub(super) fn show(
        self,
        ui: &mut egui::Ui,
        palette: &Palette,
        contents: impl FnOnce(&mut egui::Ui),
    ) -> Option<Response> {
        let Self {
            id,
            label,
            max_height,
            is_always_stop,
        } = self;
        let mut area = ScrollArea::vertical()
            .id_salt(id)
            .max_height(max_height)
            .min_scrolled_height(max_height.min(LEAST_HEIGHT))
            .auto_shrink([false, true]);
        // Where the keys of the last frame led.
        if let Some(offset) = ui.data_mut(|d| d.remove_temp(id)) {
            area = area.vertical_scroll_offset(offset);
        }
        let area = area.show(ui, contents);
        let page = area.inner_rect.height();
        let end = (area.content_size.y - page).max(0.0);
        // Less than a point is only rounding.
        if end < 1.0 && !is_always_stop {
            return None;
        }
        let place = ui.interact(area.inner_rect, id, Sense::focusable_noninteractive());
        place.widget_info(|| WidgetInfo::labeled(Role::ScrollView, ui.is_enabled(), label));
        takes_keyboard(ui, &place);
        paint_focus_ring(ui, &place, CornerRadius::same(radius::SM), palette);
        if place.has_focus() {
            keep_arrows(ui, id);
            scroll(ui, id, area.state.clamped_offset().y, page, end);
        }
        Some(place)
    }
}

/// Scroll the box `id`, which is at `from`, with the keys of this frame.
fn scroll(ui: &egui::Ui, id: Id, from: f32, page: f32, end: f32) {
    let keys = plain_keys(ui);
    if keys.is_empty() {
        return;
    }
    let by_page = page * SCROLL_PAGE;
    let mut to = from;
    for key in keys {
        to = match key {
            Key::ArrowUp => to - SCROLL_LINE,
            Key::ArrowDown => to + SCROLL_LINE,
            Key::PageUp => to - by_page,
            Key::PageDown => to + by_page,
            Key::Home => 0.0,
            Key::End => end,
            _ => to,
        }
        .clamp(0.0, end);
    }
    ui.data_mut(|d| d.insert_temp(id, to));
    ui.ctx().request_repaint();
}

/// The keys without modifiers that were pressed in this frame, in their order.
pub(super) fn plain_keys(ui: &egui::Ui) -> Vec<Key> {
    ui.input(|i| {
        let keys = i.events.iter().filter_map(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } => Some(*key),
            _ => None,
        });
        keys.collect()
    })
}

/// Keep egui from moving the focus off `control`, which has it, at an arrow key.
pub(super) fn keep_arrows(ui: &egui::Ui, control: Id) {
    let filter = EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(control, filter);
        // The filter counts only from the second frame with the focus on. A Tab has
        // moved the focus by now, so only an arrow can be left.
        m.move_focus(FocusDirection::None);
    });
}
