//! The right-click menu and its size and wardrobe choices. Drawing and
//! picking share the same controls, including partially visible outfits.
mod grid;
mod paint;
mod preview;

use super::Guide;
use crate::{
    brain::{ease, smooth},
    new_year::{self, Calendar},
    pet::Pet,
    render::{Drawing, Renderer, View},
    rig::{Outfit, Rig},
    settings::SIZES,
    strings::Language,
};
use glam::Vec2;
use grid::{CELL, COLUMNS, GRID, GRID_SIZE, Grid};
use preview::Preview;
use wgpu::{BindGroup, TextureFormat};
use winit::{
    keyboard::{Key, NamedKey},
    window::{CursorIcon, Window},
};

// She stands on the left, over the full height. Everything about her hangs
// from one column on the right.
const PAD: f32 = 24.;
#[cfg(test)]
const STAGE: Vec2 = Vec2::ZERO;
const STAGE_WIDTH: f32 = 264.;
const STAGE_SIZE: Vec2 = Vec2::new(STAGE_WIDTH, SIZE.y);
const COLUMN: f32 = STAGE_WIDTH + PAD;
const SIZE: Vec2 = Vec2::new(COLUMN + GRID_SIZE.x + PAD, GRID.y + GRID_SIZE.y + 56.);
const RIGHT: f32 = SIZE.x - PAD;
// Where her soles touch the stage.
const SOLES: Vec2 = Vec2::new(STAGE_WIDTH * 0.5, SIZE.y - 40.);
const MARGIN: f32 = 16.;
const HEADER: f32 = 64.;
const TITLE_Y: f32 = 40.;
const POPUP: Vec2 = Vec2::new(224., 144.);
const CAPTION_HEIGHT: f32 = 30.;
const OPEN_TIME: f32 = 0.5;
const CLOSE_TIME: f32 = 0.46;
const ANCHOR: Vec2 = Vec2::new(0., 0.99);

// In release order, matching the localized labels. The thumbnail cache only spans
// the viewport and one more row. See export_skin_previews.
const SKINS: &[(Outfit, &[u8])] = &[
    (
        Outfit::Default,
        include_bytes!("../../assets/skins/default.png"),
    ),
    (
        Outfit::Santa,
        include_bytes!("../../assets/skins/santa.png"),
    ),
    (
        Outfit::Sheep,
        include_bytes!("../../assets/skins/sheep.png"),
    ),
];

fn catalog_len(calendar: Calendar) -> usize {
    SKINS
        .iter()
        .take_while(|(outfit, _)| calendar.allows(*outfit))
        .count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Sizes,
    Wardrobe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open(Page),
    Outfit(Outfit),
    Size(u16),
    SendHome,
    Close,
}

#[derive(Clone, Copy)]
struct Button {
    action: Action,
    at: Vec2,
    size: Vec2,
}

impl Button {
    fn center(self) -> Vec2 {
        self.at + self.size * 0.5
    }
}

// The art has clear margins of its own, so it may reach under the caption.
fn preview_side(scale: f32) -> f32 {
    ((CELL.y - CAPTION_HEIGHT + 16.) * scale).round().max(1.)
}

fn buttons(grid: &Grid, page: Page) -> Vec<Button> {
    let mut items = Vec::with_capacity(10);
    let mut add = |action, at, size| items.push(Button { action, at, size });
    match page {
        Page::Main => {
            let row = Vec2::new(POPUP.x - 16., 40.);
            add(Action::Open(Page::Wardrobe), Vec2::new(8., 8.), row);
            add(Action::Open(Page::Sizes), Vec2::new(8., 48.), row);
            add(Action::SendHome, Vec2::new(8., 96.), row);
        }
        Page::Sizes => {
            add(
                Action::Open(Page::Main),
                Vec2::new(8., 6.),
                Vec2::new(POPUP.x - 16., 36.),
            );
            let cell = Vec2::new((POPUP.x - 32.) * 0.5, 38.);
            for (i, percent) in SIZES.into_iter().enumerate() {
                let at = Vec2::new(
                    12. + (i % 2) as f32 * (cell.x + 8.),
                    48. + (i / 2) as f32 * 46.,
                );
                add(Action::Size(percent), at, cell);
            }
        }
        Page::Wardrobe => {
            for i in grid.visible() {
                add(Action::Outfit(SKINS[i].0), grid.position(i), grid.cell());
            }
            add(
                Action::Close,
                Vec2::new(RIGHT - 25., TITLE_Y - 17.),
                Vec2::splat(34.),
            );
        }
    }
    items
}

#[derive(Clone, Copy)]
struct Layout {
    origin: Vec2,
    scale: f32,
}

impl Layout {
    fn popup(view: &View, dpi: f32, cursor: Vec2) -> Self {
        let screen = Vec2::from_array(view.size.map(|v| v as f32));
        let scale = dpi.min((screen / (POPUP + 16.)).min_element());
        let size = POPUP * scale;
        let margin = Vec2::splat(8. * scale);
        let high = (screen - size - margin).max(margin);
        let mut origin = cursor + Vec2::new(10., -28.) * scale;
        if origin.x > high.x {
            origin.x = cursor.x - size.x - 10. * scale;
        }
        Self {
            origin: origin.clamp(margin, high).round(),
            scale,
        }
    }

    fn new(view: &View, dpi: f32, pet: Vec2) -> Self {
        let screen = Vec2::from_array(view.size.map(|v| v as f32));
        let scale = dpi.min((screen / (SIZE + 2. * MARGIN)).min_element());
        let margin = MARGIN * scale;
        let size = SIZE * scale;
        // Bring the stage to the pet, so she needn't cross the controls. Open
        // just above her on any screen, a short hop away from the pointer.
        let x = pet.x - (SOLES.x + 64.) * scale;
        let y = pet.y - (SOLES.y + 150.) * scale;
        let origin = Vec2::new(x, y).clamp(
            Vec2::splat(margin),
            (screen - size - margin).max(Vec2::splat(margin)),
        );
        Self {
            origin: origin.round(),
            scale,
        }
    }

    // Anchor the preview to her feet instead of fitting each new silhouette.
    // Otherwise, turning sideways would zoom in and a hop would be invisible.
    fn pet_view(
        self,
        view: &View,
        desktop: (Vec2, Vec2),
        pose: (Vec2, Vec2),
        zoom: f32,
        progress: f32,
    ) -> View {
        if progress == 0. {
            return View { ..*view };
        }
        let from = view.screen((desktop.0 + desktop.1) * 0.5);
        // Every size stands on the same floor and grows upward from it.
        let full = (STAGE_SIZE - 10.).min_element() * self.scale / 2.17;
        let fit = full * (0.4 + 0.6 * (zoom * 0.5).sqrt());
        let to = self.origin + SOLES * self.scale - Vec2::Y * ANCHOR.y * fit;
        // Leave a few frames at both ends for pushing off and settling.
        // Horizontal travel eases to rest, while gravity carries the jump.
        let flight = ((progress - 0.09) / 0.75).clamp(0., 1.);
        let t = smooth(flight);
        let scale = view.scale + (fit - view.scale) * t;
        let anchor = ((pose.0 + pose.1) * 0.5).lerp(ANCHOR, ease(progress, 0.18, 0.78));
        let rise = 38. * self.scale + (from.y - to.y).abs() * 0.25;
        let mut position = from.lerp(to, t);
        let arc = from.y + (to.y - from.y) * flight - 4. * flight * (1. - flight) * rise;
        // Keep the soles planted through the push-off, including a seated
        // or reclining pose. At the screen edge protect both hair and hat.
        let planted = view.screen(desktop.0).y - (anchor.y - pose.0.y) * scale;
        position.y = arc + (planted - from.y) * (1. - ease(progress, 0.09, 0.22));
        let min = Vec2::new(anchor.x - pose.0.x, pose.1.y - anchor.y) * scale;
        let max = Vec2::new(pose.1.x - anchor.x, anchor.y - pose.0.y) * scale;
        let screen = Vec2::from_array(view.size.map(|v| v as f32));
        // The wardrobe can be dragged beyond its parent's bounds. Protect
        // the arc at the screen edge without pushing the landing spot away.
        position = position.clamp(min.min(to), (screen - max).max(min).max(to));
        View {
            origin: position - anchor * Vec2::new(1., -1.) * scale,
            scale,
            ..*view
        }
    }

    fn local(self, p: Vec2) -> Vec2 {
        (p - self.origin) / self.scale
    }

    fn contains(self, p: Vec2, size: Vec2) -> bool {
        let p = self.local(p);
        p.cmpge(Vec2::ZERO).all() && p.cmplt(size).all()
    }

    fn hit(self, p: Vec2, items: &[Button]) -> Option<Action> {
        let p = self.local(p);
        items
            .iter()
            .find(|b| {
                (!matches!(b.action, Action::Outfit(_))
                    || (GRID.y..GRID.y + GRID_SIZE.y).contains(&p.y))
                    && p.cmpge(b.at).all()
                    && p.cmplt(b.at + b.size).all()
            })
            .map(|b| b.action)
    }
}

// The wardrobe has its own surface, but both surfaces see the very same
// jump. Work in the pet window's pixels until the last projection.
struct WardrobeWindow {
    origin: Vec2,
    scale: f32,
    size: [u32; 2],
}

impl WardrobeWindow {
    fn project(&self, view: &View) -> View {
        View {
            size: self.size,
            origin: (view.origin - self.origin) / self.scale,
            scale: view.scale / self.scale,
            paper: wgpu::Color::TRANSPARENT,
        }
    }
}

struct PanelDrag {
    press: Vec2,
    origin: Vec2,
    moving: bool,
}

pub struct Menu {
    guide: Guide,
    page: Page,
    popup: Layout,
    layout: Layout,
    max_origin: Vec2,
    drag: Option<PanelDrag>,
    positioned: bool,
    cursor: Vec2,
    cursor_icon: CursorIcon,
    hot: Option<Action>,
    pressed: Option<Action>,
    // Shown as a ring only while the keyboard is choosing.
    keyboard: bool,
    focused: bool,
    window: Option<WardrobeWindow>,
    items: Vec<Button>,
    grid: Grid,
    preview: Option<Box<Preview>>,
    thumbnails: Option<BindGroup>,
    // Follows the chosen size, so she grows instead of jumping.
    zoom: Option<f32>,
    progress: f32,
    closing: bool,
}

impl Menu {
    pub fn new(
        renderer: &Renderer,
        format: TextureFormat,
        view: &View,
        dpi: f32,
        cursor: Vec2,
        language: Language,
        outfit: Outfit,
    ) -> Self {
        let selected = SKINS.iter().position(|s| s.0 == outfit).unwrap_or(0);
        let grid = Grid::new(catalog_len(new_year::calendar()), selected);
        let layout = Layout::new(view, dpi, cursor);
        let screen = Vec2::from_array(view.size.map(|v| v as f32));
        let popup = Layout::popup(view, dpi, cursor);
        let items = buttons(&grid, Page::Main);
        Self {
            guide: Guide::new(&renderer.d, format, language),
            page: Page::Main,
            popup,
            layout,
            max_origin: (screen - SIZE * layout.scale).floor().max(Vec2::ZERO),
            drag: None,
            positioned: false,
            cursor,
            cursor_icon: CursorIcon::Default,
            hot: popup.hit(cursor, &items),
            pressed: None,
            keyboard: false,
            focused: false,
            window: None,
            items,
            grid,
            preview: None,
            thumbnails: None,
            zoom: None,
            progress: 0.,
            closing: false,
        }
    }

    pub fn advance(&mut self, elapsed: f32, rig: &Rig, desktop: &Pet, zoom: f32) -> bool {
        if self.page != Page::Wardrobe {
            return false;
        }
        let before = self.progress;
        let shown = *self.zoom.get_or_insert(zoom);
        let next = shown + (zoom - shown) * (1. - (-14. * elapsed.min(0.08)).exp());
        let next = if (zoom - next).abs() < 0.002 {
            zoom
        } else {
            next
        };
        self.zoom = Some(next);
        let duration = if self.closing { -CLOSE_TIME } else { OPEN_TIME };
        self.progress = (before + elapsed.min(0.08) / duration).clamp(0., 1.);
        let pointer = self.contains(self.cursor).then(|| {
            let offset = self.layout.local(self.cursor) - (SOLES - Vec2::Y * 113.);
            (offset * Vec2::new(0.003, -0.005)).clamp_length_max(0.85)
        });
        let preview = self
            .preview
            .get_or_insert_with(|| Box::new(Preview::new(rig, desktop)));
        let changed = preview.advance(elapsed.min(0.08), rig, desktop, self.progress, pointer);
        changed || self.progress != before || next != shown
    }

    pub fn start_turn(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.start_turn();
        }
    }

    pub fn ready_to_dress(&self) -> bool {
        self.closing || self.preview.as_ref().is_none_or(|p| p.ready_to_dress())
    }

    pub fn change_outfit(&mut self, rig: &Rig) {
        if let Some(preview) = &mut self.preview {
            preview.pet.change_outfit(rig);
        }
    }

    pub fn set_calendar(&mut self, calendar: Calendar) -> bool {
        let count = catalog_len(calendar);
        if self.closing || self.grid.count == count {
            return false;
        }
        self.grid = Grid::new(count, count - 1);
        self.thumbnails = None;
        self.refresh();
        true
    }

    pub fn show(&mut self, page: Page) {
        if self.closing {
            return;
        }
        let keyboard = self.keyboard;
        self.page = page;
        self.refresh();
        if keyboard {
            self.keyboard = true;
            self.hot = Some(match page {
                Page::Main => Action::Open(Page::Sizes),
                Page::Sizes => Action::Size(SIZES[0]),
                Page::Wardrobe => Action::Outfit(SKINS[self.grid.visible().start].0),
            });
        }
    }

    pub fn choosing_size(&self) -> bool {
        self.page == Page::Sizes
    }

    fn active_layout(&self) -> Layout {
        if self.page == Page::Wardrobe {
            self.layout
        } else {
            self.popup
        }
    }

    pub fn dismiss(&mut self) {
        self.closing = true;
        self.drag = None;
        self.grid.end_drag();
        self.hot = None;
        self.pressed = None;
    }

    pub fn finished(&self) -> bool {
        self.closing && self.progress == 0.
    }

    pub fn contains(&self, p: Vec2) -> bool {
        let size = if self.page == Page::Wardrobe {
            SIZE
        } else {
            POPUP
        };
        !self.closing && (self.captures_pointer() || self.active_layout().contains(p, size))
    }

    pub fn captures_pointer(&self) -> bool {
        self.drag.is_some() || self.grid.dragging()
    }

    // Keep automatic placement until this particular pet's panel is moved.
    // Remember logical coordinates so changing display scale keeps it reachable.
    pub fn position(&self) -> Option<Vec2> {
        self.positioned
            .then_some(self.layout.origin / self.layout.scale)
    }

    pub fn restore_position(&mut self, position: Vec2) {
        self.layout.origin = (position * self.layout.scale)
            .round()
            .clamp(Vec2::ZERO, self.max_origin);
        self.positioned = true;
    }

    pub fn window_size() -> Vec2 {
        SIZE + 2. * MARGIN
    }

    // Keep the original short jump to a panel just above her. The native
    // window includes a transparent margin outside the panel's outline.
    pub fn window_origin(&self) -> Vec2 {
        self.layout.origin / self.layout.scale - MARGIN
    }

    // winit on macOS sends Focused(false) when it creates the window,
    // before the first Focused(true). Only close on an actual loss of focus.
    pub fn focus_changed(&mut self, focused: bool) -> Option<Action> {
        let was_focused = std::mem::replace(&mut self.focused, focused);
        (was_focused && !focused).then_some(Action::Close)
    }

    pub fn fit_window(&mut self, size: [u32; 2], dpi: f32) {
        self.window
            .get_or_insert(WardrobeWindow {
                origin: Vec2::ZERO,
                scale: 1.,
                size,
            })
            .size = size;
        let screen = Vec2::from_array(size.map(|v| v as f32));
        let scale = dpi.min((screen / Self::window_size()).min_element());
        self.layout = Layout {
            origin: ((screen - SIZE * scale) * 0.5).round(),
            scale,
        };
        self.cursor = Vec2::splat(-1.);
        self.thumbnails = None;
        self.refresh();
    }

    pub fn place_window(&mut self, origin: Vec2, scale: f32) {
        if let Some(window) = &mut self.window {
            window.origin = origin;
            window.scale = scale;
        }
    }

    pub fn jumping(&self) -> bool {
        self.page == Page::Wardrobe && self.progress < 1.
    }

    fn pose<'a>(&'a self, desktop: &'a Drawing) -> &'a Drawing {
        self.preview
            .as_ref()
            .filter(|_| self.progress > 0.)
            .map_or(desktop, |p| &p.pet.drawing)
    }

    fn jump_view(&self, home: &View, desktop: &Drawing, zoom: f32) -> View {
        let layout = self.window.as_ref().map_or(self.layout, |w| Layout {
            origin: w.origin + self.layout.origin * w.scale,
            scale: self.layout.scale * w.scale,
        });
        layout.pet_view(
            home,
            desktop.bounds(),
            self.pose(desktop).bounds(),
            self.zoom.unwrap_or(zoom),
            self.progress,
        )
    }

    pub fn drag_area(&self) -> bool {
        if self.page != Page::Wardrobe || !self.contains(self.cursor) {
            return false;
        }
        let p = self.layout.local(self.cursor);
        (p.x < STAGE_WIDTH || p.y < HEADER)
            && self.active_layout().hit(self.cursor, &self.items).is_none()
    }

    pub fn sync_cursor(&mut self, window: &Window) {
        let icon = if self.drag.as_ref().is_some_and(|d| d.moving) {
            CursorIcon::Grabbing
        } else if self.hot.is_some() {
            CursorIcon::Pointer
        } else if self.drag_area() && !self.grid.dragging() {
            CursorIcon::Grab
        } else {
            CursorIcon::Default
        };
        if self.cursor_icon != icon {
            self.cursor_icon = icon;
            window.set_cursor(icon);
        }
    }

    pub fn moved(&mut self, p: Vec2) -> bool {
        if self.closing || self.cursor == p {
            return false;
        }
        let was_draggable = self.drag_area();
        self.cursor = p;
        if let Some(drag) = &mut self.drag {
            let travel = p - drag.press;
            if !drag.moving && travel.length() < 4. * self.layout.scale {
                return false;
            }
            drag.moving = true;
            self.hot = None;
            self.pressed = None;
            self.layout.origin = (drag.origin + travel)
                .round()
                .clamp(Vec2::ZERO, self.max_origin);
            self.positioned = true;
            return true;
        }
        if self.grid.dragging() {
            let start = self.grid.visible().start;
            if self.grid.drag(self.layout.local(p).y) {
                self.scrolled(start);
                return true;
            }
            return false;
        }
        let hot = self.active_layout().hit(p, &self.items);
        let keyboard = std::mem::take(&mut self.keyboard);
        std::mem::replace(&mut self.hot, hot) != hot
            || keyboard
            || was_draggable != self.drag_area()
    }

    pub fn end_drag(&mut self) -> bool {
        if self.drag.take().is_some_and(|d| d.moving) || self.grid.dragging() {
            self.grid.end_drag();
            self.hot = self.active_layout().hit(self.cursor, &self.items);
            return true;
        }
        false
    }

    pub fn click(&mut self, down: bool) -> Option<Action> {
        // A quick second press shouldn't activate an invisible control.
        if self.closing
            || (self.page == Page::Wardrobe && self.progress < 0.4 && self.contains(self.cursor))
        {
            return None;
        }
        if (!down && self.end_drag()) || (down && self.captures_pointer()) {
            return None;
        }
        let start = self.grid.visible().start;
        if down
            && self.page == Page::Wardrobe
            && self.grid.begin_drag(self.layout.local(self.cursor))
        {
            self.scrolled(start);
            return None;
        }
        let hit = self.active_layout().hit(self.cursor, &self.items);
        if down {
            if self.drag_area() {
                self.drag = Some(PanelDrag {
                    press: self.cursor,
                    origin: self.layout.origin,
                    moving: false,
                });
            }
            self.keyboard = false;
            self.pressed = hit;
            (!self.contains(self.cursor)).then_some(Action::Close)
        } else {
            self.pressed.take().filter(|action| Some(*action) == hit)
        }
    }

    fn refresh(&mut self) {
        self.drag = None;
        self.items = buttons(&self.grid, self.page);
        self.guide.sheet = None;
        self.hot = self.active_layout().hit(self.cursor, &self.items);
        self.pressed = None;
        self.keyboard = false;
    }

    pub fn scroll(&mut self, pixels: f32) -> bool {
        if self.page != Page::Wardrobe
            || self.closing
            || self.captures_pointer()
            || !self.grid.contains(self.layout.local(self.cursor))
        {
            return false;
        }
        let start = self.grid.visible().start;
        if !self.grid.scroll(pixels) {
            return false;
        }
        self.scrolled(start);
        true
    }

    fn scrolled(&mut self, old_start: usize) {
        if self.grid.visible().start != old_start {
            self.thumbnails = None;
            self.guide.sheet = None;
        }
        self.items = buttons(&self.grid, self.page);
        self.pressed = None;
        self.hot = self.active_layout().hit(self.cursor, &self.items);
    }

    fn focus_skin(&mut self, index: usize) {
        let start = self.grid.visible().start;
        if self.grid.reveal(index) {
            self.scrolled(start);
        }
        self.hot = Some(Action::Outfit(SKINS[index].0));
    }

    pub fn key(&mut self, key: &Key, repeat: bool) -> Option<Action> {
        let Key::Named(key) = key else { return None };
        if self.closing || self.captures_pointer() && *key != NamedKey::Escape {
            return None;
        }
        self.keyboard = true;
        if self.page != Page::Wardrobe {
            let index = self.items.iter().position(|b| Some(b.action) == self.hot);
            let last = self.items.len() - 1;
            let next = match key {
                NamedKey::Escape | NamedKey::ArrowLeft
                    if self.choosing_size()
                        && (*key == NamedKey::Escape || index.is_none_or(|i| i % 2 != 0)) =>
                {
                    return Some(Action::Open(Page::Main));
                }
                NamedKey::Escape => return Some(Action::Close),
                NamedKey::Enter | NamedKey::Space if !repeat => return self.hot,
                NamedKey::ArrowRight if self.page == Page::Main => {
                    return self.hot.filter(|a| matches!(a, Action::Open(_)));
                }
                NamedKey::Home => 0,
                NamedKey::End => last,
                NamedKey::ArrowDown if self.choosing_size() => index.map_or(1, |i| match i {
                    0 => 1,
                    1 | 2 => i + 2,
                    _ => 0,
                }),
                NamedKey::ArrowUp if self.choosing_size() => index.map_or(last, |i| match i {
                    0 => last,
                    1 | 2 => 0,
                    _ => i - 2,
                }),
                NamedKey::ArrowRight | NamedKey::Tab | NamedKey::ArrowDown => {
                    index.map_or(0, |i| (i + 1) % self.items.len())
                }
                NamedKey::ArrowLeft | NamedKey::ArrowUp => {
                    index.map_or(last, |i| (i + last) % self.items.len())
                }
                _ => return None,
            };
            self.hot = Some(self.items[next].action);
            return None;
        }
        let skins = &SKINS[..self.grid.count];
        let focused = skins
            .iter()
            .position(|s| self.hot == Some(Action::Outfit(s.0)));
        if let Some(i) = focused {
            let step = match key {
                NamedKey::ArrowUp => -(COLUMNS as isize),
                NamedKey::ArrowDown => COLUMNS as isize,
                NamedKey::ArrowLeft => -1,
                NamedKey::ArrowRight | NamedKey::Tab => 1,
                _ => 0,
            };
            if step != 0
                && let Some(next) = i.checked_add_signed(step).filter(|&j| j < skins.len())
            {
                self.focus_skin(next);
                return None;
            }
        }
        let index = self.items.iter().position(|b| Some(b.action) == self.hot);
        let last = self.items.len() - 1;
        let next = match key {
            NamedKey::Escape => return Some(Action::Close),
            NamedKey::Enter | NamedKey::Space if !repeat && self.progress >= 0.4 => {
                return self.hot;
            }
            NamedKey::PageUp | NamedKey::PageDown | NamedKey::Home | NamedKey::End => {
                let i = focused.unwrap_or(self.grid.visible().start);
                let next = match key {
                    NamedKey::PageUp => i.saturating_sub(2 * COLUMNS),
                    NamedKey::PageDown => (i + 2 * COLUMNS).min(skins.len() - 1),
                    NamedKey::Home => 0,
                    _ => skins.len() - 1,
                };
                self.focus_skin(next);
                return None;
            }
            NamedKey::Tab | NamedKey::ArrowRight | NamedKey::ArrowDown => {
                index.map_or(0, |i| (i + 1) % self.items.len())
            }
            NamedKey::ArrowLeft | NamedKey::ArrowUp => {
                index.map_or(last, |i| (i + last) % self.items.len())
            }
            _ => return None,
        };
        let action = self.items[next].action;
        if let Action::Outfit(outfit) = action {
            self.focus_skin(skins.iter().position(|s| s.0 == outfit).unwrap());
        } else {
            self.hot = Some(action);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pet::Pet, rig::Rig, settings::Appearance, tests::capture};

    #[test]
    fn panel_and_controls_fit_even_at_screen_edges() {
        for (width, height, dpi) in [
            (1024, 704, 1.),
            (1800, 1200, 1.5),
            (512, 400, 2.),
            (200, 155, 1.),
        ] {
            let view = View::new(width, height, 1.);
            let screen = Vec2::new(width as f32, height as f32);
            for spot in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE, Vec2::splat(0.5)] {
                for page in [Page::Main, Page::Sizes, Page::Wardrobe] {
                    let (layout, size) = if page == Page::Wardrobe {
                        (Layout::new(&view, dpi, spot * screen), SIZE)
                    } else {
                        (Layout::popup(&view, dpi, spot * screen), POPUP)
                    };
                    assert!(layout.origin.cmpge(Vec2::ZERO).all());
                    assert!((layout.origin + size * layout.scale).cmple(screen).all());
                    assert!(!layout.contains(layout.origin - Vec2::ONE, size));
                    let controls = buttons(&Grid::new(SKINS.len(), 0), page);
                    for b in &controls {
                        if matches!(b.action, Action::Outfit(_)) && b.at.y >= GRID.y + GRID_SIZE.y {
                            continue;
                        }
                        let point = layout.origin + b.center() * layout.scale;
                        assert!(layout.contains(point, size));
                        assert_eq!(layout.hit(point, &controls), Some(b.action));
                    }
                }
            }
        }
    }

    #[test]
    fn preview_lifts_from_the_current_pose_and_fits_the_left_pane() {
        for zoom in SIZES.map(|s| f32::from(s) / 100.) {
            for (w, h, dpi) in [(2048, 1440, 2.), (1280, 760, 1.), (520, 320, 1.5)] {
                let view = crate::desktop::view(w, h, dpi, zoom);
                let bounds = (Vec2::new(-0.98, 0.), Vec2::new(0.98, 1.82));
                let center = (bounds.0 + bounds.1) * 0.5;
                let layout = Layout::new(&view, dpi, view.screen(center));
                let at = |p| layout.pet_view(&view, bounds, bounds, zoom, p);
                assert_eq!(at(0.).origin, view.origin);
                assert_eq!(at(0.).scale, view.scale);
                let open = at(1.);
                let midway = at(0.5).screen(center);
                assert!(midway.y < (view.screen(center).y + open.screen(center).y) * 0.5);
                let inside = |p| {
                    let local = layout.local(open.screen(p));
                    local.cmpge(STAGE).all() && local.cmple(STAGE + STAGE_SIZE).all()
                };
                assert!(inside(bounds.0) && inside(bounds.1));
                assert!(layout.local(open.screen(Vec2::ZERO)).distance(SOLES) < 0.001);
            }
        }
    }

    #[test]
    fn dragging_the_header_or_preview_preserves_clicks_and_keeps_the_panel_reachable()
    -> anyhow::Result<()> {
        let rig = Rig::load()?;
        let camera = capture::Camera::new(&rig, 1400, 940, 1.)?;
        let mut menu = Menu::new(
            &camera.renderer,
            TextureFormat::Rgba8Unorm,
            &camera.view,
            1.5,
            Vec2::new(620., 820.),
            Language::Korean,
            Outfit::Default,
        );
        menu.show(Page::Wardrobe);
        menu.progress = 1.;
        let point = |menu: &Menu, local: Vec2| menu.layout.origin + local * menu.layout.scale;
        let title = Vec2::new(COLUMN + 14., TITLE_Y);
        let header = Vec2::new(RIGHT - 34., 12.);
        let preview = STAGE + STAGE_SIZE * 0.5;
        let origin = menu.layout.origin;
        menu.moved(point(&menu, title));
        assert_eq!(menu.click(true), None);
        menu.moved(menu.cursor + Vec2::splat(2.));
        assert_eq!(menu.click(false), None);
        assert_eq!(menu.position(), None);
        assert_eq!(menu.layout.origin, origin);

        menu.moved(point(&menu, header));
        menu.click(true);
        assert!(menu.captures_pointer());
        let offset = Vec2::new(-90., 65.);
        assert!(menu.moved(menu.cursor + offset));
        assert_eq!(menu.layout.origin, origin + offset);
        assert_eq!(menu.click(false), None);
        assert!(!menu.captures_pointer());
        let saved = menu.position().unwrap();
        let card = menu
            .items
            .iter()
            .find(|b| b.action == Action::Outfit(Outfit::Santa))
            .unwrap();
        menu.moved(point(&menu, card.center()));
        menu.click(true);
        assert!(!menu.captures_pointer());
        assert_eq!(menu.click(false), Some(Action::Outfit(Outfit::Santa)));

        for area in [title, preview] {
            let at = point(&menu, area);
            menu.moved(at);
            menu.click(true);
            menu.moved(Vec2::splat(-2000.));
            assert_eq!(menu.layout.origin, Vec2::ZERO);
            assert!(menu.contains(menu.cursor));
            menu.moved(Vec2::splat(4000.));
            assert_eq!(menu.layout.origin, menu.max_origin);
            menu.moved(at);
            assert_eq!(menu.click(false), None);
            assert_eq!(menu.layout.origin, origin + offset);
        }
        menu.moved(point(&menu, header));
        menu.click(true);
        menu.moved(Vec2::splat(-2000.));
        assert_eq!(menu.click(false), None);
        menu.restore_position(saved);
        assert_eq!(menu.layout.origin, origin + offset);
        menu.moved(point(&menu, Vec2::new(RIGHT - 8., TITLE_Y)));
        menu.click(true);
        assert!(!menu.captures_pointer());
        assert_eq!(menu.click(false), Some(Action::Close));
        Ok(())
    }

    #[test]
    fn an_open_wardrobe_unlocks_sheep_at_midnight() -> anyhow::Result<()> {
        use crate::{Rc, Wardrobe};

        let before = Calendar::at(2026, 12, 31, 23, 59, 59, 999);
        let midnight = Calendar::at(2027, 1, 1, 0, 0, 0, 0);
        let mut rig = Rc::new(Rig::load()?);
        let mut look = Appearance::default();
        let mut camera = capture::Camera::new(&rig, 1504, 900, 1.)?;
        let mut pet = Pet::new(&rig, 42, camera.view.limits());
        let format = TextureFormat::Rgba8Unorm;
        let mut menu = Menu::new(
            &camera.renderer,
            format,
            &camera.view,
            2.,
            Vec2::new(720., 720.),
            Language::Korean,
            Outfit::Default,
        );
        menu.show(Page::Wardrobe);
        menu.set_calendar(before);
        for _ in 0..20 {
            menu.advance(0.05, &rig, &pet, 1.);
        }
        let sheep = Action::Outfit(Outfit::Sheep);
        let santa = Action::Outfit(Outfit::Santa);
        assert!(!menu.items.iter().any(|b| b.action == sheep));
        for key in [NamedKey::End, NamedKey::PageDown] {
            menu.key(&Key::Named(key), false);
            assert_eq!(menu.key(&Key::Named(NamedKey::Enter), false), Some(santa));
            menu.key(&Key::Named(NamedKey::ArrowRight), false);
            assert_ne!(menu.hot, Some(sheep));
        }
        let target = before.prepare(&mut look, rig.outfit);
        let mut wardrobe = Wardrobe::prepare(target, &camera.renderer, format, [])?;
        assert!(!wardrobe.dress(look.outfit, &mut pet, &mut rig, &mut camera.renderer));
        let draw = |camera: &mut capture::Camera,
                    menu: &mut Menu,
                    look: &Appearance,
                    pet: &Pet,
                    name: &str|
         -> anyhow::Result<()> {
            let frame = camera.record(|r, enc, target, view| {
                menu.paint(r, enc, target, view, look, &pet.drawing);
            })?;
            if let Some(dir) = std::env::var_os("MIGU_OUT") {
                capture::save(std::path::Path::new(&dir).join(name), 1504, 900, &frame)?;
            }
            Ok(())
        };
        menu.moved(Vec2::ZERO);
        draw(&mut camera, &mut menu, &look, &pet, "before.png")?;
        // A press begun on Santa must not commit a different outfit at midnight.
        let at = GRID + GRID_SIZE * Vec2::new(0.83, 0.5);
        menu.moved(menu.layout.origin + at * menu.layout.scale);
        assert_eq!(menu.hot, Some(santa));
        menu.click(true);
        assert_eq!(midnight.prepare(&mut look, rig.outfit), target);
        assert!(menu.set_calendar(midnight));
        assert_eq!(menu.click(false), None);
        assert!(menu.ready_to_dress());
        assert!(wardrobe.dress(look.outfit, &mut pet, &mut rig, &mut camera.renderer));
        menu.change_outfit(&rig);
        assert_eq!(menu.hot, Some(sheep));
        menu.click(true);
        assert_eq!(menu.click(false), Some(sheep));
        menu.moved(Vec2::ZERO);
        draw(&mut camera, &mut menu, &look, &pet, "after.png")?;
        assert!(!menu.set_calendar(Calendar::at(2027, 1, 2, 0, 0, 0, 0)));
        menu.key(&Key::Named(NamedKey::End), false);
        assert_eq!(menu.key(&Key::Named(NamedKey::Enter), false), Some(sheep));
        Ok(())
    }

    #[test]
    fn separate_wardrobe_uses_its_own_scale_origin_and_hit_targets() -> anyhow::Result<()> {
        let rig = Rig::load()?;
        let [w, h] = Menu::window_size().as_uvec2().to_array();
        let mut camera = capture::Camera::new(&rig, w, h, 1.)?;
        let desktop = crate::desktop::view(3840, 2160, 2., 1.);
        let mut pet = Pet::new(&rig, 123, desktop.limits());
        pet.brain.x = desktop.limits().x * 0.75;
        pet.pose(&rig);
        let mut menu = Menu::new(
            &camera.renderer,
            TextureFormat::Rgba8Unorm,
            &desktop,
            2.,
            desktop.screen(Vec2::ZERO),
            Language::Korean,
            Outfit::Default,
        );
        menu.show(Page::Wardrobe);
        menu.set_calendar(Calendar::at(2027, 1, 2, 0, 0, 0, 0));
        assert_eq!(menu.focus_changed(false), None);
        assert_eq!(menu.focus_changed(true), None);
        for dpi in [2., 1.5, 1.] {
            let size = (Menu::window_size() * dpi).as_uvec2().to_array();
            menu.fit_window(size, dpi);
            let corner = Vec2::new(420., 580.);
            let ratio = 2. / dpi;
            menu.place_window(corner, ratio);
            let takeoff = menu.jump_view(&desktop, &pet.drawing, 1.);
            assert_eq!(takeoff.origin, desktop.origin);
            assert_eq!(takeoff.scale, desktop.scale);
            let view = menu.window.as_ref().unwrap().project(&takeoff);
            assert_eq!(view.paper, wgpu::Color::TRANSPARENT);
            let foot = pet.drawing.bounds().0;
            assert!((corner + view.screen(foot) * ratio).distance(desktop.screen(foot)) < 0.001);
            assert_eq!(menu.hot, None);
            for item in &menu.items {
                let point = menu.layout.origin + item.center() * dpi;
                assert_eq!(menu.layout.hit(point, &menu.items), Some(item.action));
                assert!(point.cmplt(Vec2::from_array(size.map(|n| n as f32))).all());
            }
        }
        for _ in 0..12 {
            menu.advance(0.05, &rig, &pet, 1.);
        }
        let landed = menu.jump_view(&desktop, &pet.drawing, 1.);
        let local = menu.window.as_ref().unwrap().project(&landed);
        assert!(menu.layout.local(local.screen(Vec2::ZERO)).distance(SOLES) < 0.001);
        let frame = camera.record(|renderer, enc, target, _| {
            menu.paint(
                renderer,
                enc,
                target,
                &desktop,
                &Appearance::default(),
                &pet.drawing,
            );
        })?;
        if let Some(dir) = std::env::var_os("MIGU_OUT") {
            capture::save(std::path::Path::new(&dir).join("picker.png"), w, h, &frame)?;
        }
        assert_eq!(frame[3], 0);
        let at = |x: u32, y: u32| frame[((y * w + x) * 4 + 3) as usize];
        assert_eq!(at(w / 2, h / 2), 255);
        assert!((0..w).all(|x| at(x, 0) == 0 && at(x, h - 1) == 0));
        assert!((0..h).all(|y| at(0, y) == 0 && at(w - 1, y) == 0));
        assert_eq!(menu.focus_changed(false), Some(Action::Close));
        Ok(())
    }

    #[test]
    fn one_pet_jumps_into_the_wardrobe_and_returns_from_its_new_position() -> anyhow::Result<()> {
        let rig = Rig::load()?;
        let mut camera = capture::Camera::new(&rig, 1200, 720, 1.)?;
        camera.view = crate::desktop::view(1200, 720, 1., 1.);
        let mut pet = Pet::new(&rig, 321, camera.view.limits());
        pet.brain.manual = true;
        pet.brain.x = 3.;
        pet.brain.enter(crate::brain::Action::Stand);
        for _ in 0..20 {
            pet.step(&rig);
        }
        let mut menu = Menu::new(
            &camera.renderer,
            TextureFormat::Rgba8Unorm,
            &camera.view,
            1.,
            Vec2::ZERO,
            Language::Korean,
            Outfit::Default,
        );
        menu.show(Page::Wardrobe);
        menu.fit_window(Menu::window_size().as_uvec2().to_array(), 1.);
        let start = Vec2::new(162., 92.);
        menu.place_window(start, 1.);
        let draw = |camera: &mut capture::Camera, menu: &Menu| {
            camera.record(|renderer, enc, target, view| {
                menu.paint_jump(
                    renderer,
                    enc,
                    target,
                    view,
                    &Appearance::default(),
                    &pet.drawing,
                );
            })
        };
        let original = camera.frame(&pet.drawing)?;
        assert!(draw(&mut camera, &menu)? == original);
        let (lo, hi) = pet.drawing.bounds();
        let home = camera.view.screen((lo + hi) * 0.5);
        let position = |menu: &Menu, view: &View| {
            let (a, b) = menu.pose(&pet.drawing).bounds();
            menu.jump_view(view, &pet.drawing, 1.).screen((a + b) * 0.5)
        };
        for _ in 0..5 {
            menu.advance(0.05, &rig, &pet, 1.);
        }
        let midway = position(&menu, &camera.view);
        let flight = draw(&mut camera, &menu)?;
        let ink = |pixels: &[u8], p: Vec2| {
            let [x, y] = p.as_uvec2().to_array();
            pixels[((y * 1200 + x) * 4 + 3) as usize]
        };
        assert_eq!(ink(&flight, home), 0);
        assert!(ink(&flight, midway) > 200);
        for _ in 0..6 {
            menu.advance(0.05, &rig, &pet, 1.);
        }
        let landed = position(&menu, &camera.view);
        assert!(landed.x < midway.x && midway.x < home.x);
        assert!(midway.y < (home.y + landed.y) * 0.5);
        assert!(draw(&mut camera, &menu)?.iter().all(|&v| v == 0));
        let delta = Vec2::new(200., 40.);
        menu.place_window(start + delta, 1.);
        assert!((position(&menu, &camera.view) - landed).distance(delta) < 0.01);
        menu.dismiss();
        for _ in 0..5 {
            menu.advance(0.046, &rig, &pet, 1.);
        }
        let returning = position(&menu, &camera.view);
        assert!(returning.x > midway.x + 50. && returning.x < home.x);
        assert!(ink(&draw(&mut camera, &menu)?, returning) > 200);
        for _ in 0..6 {
            menu.advance(0.046, &rig, &pet, 1.);
        }
        assert!(menu.finished());
        assert!(draw(&mut camera, &menu)? == original);
        Ok(())
    }

    #[test]
    fn per_pet_menu_draws_and_commits_only_matching_clicks() -> anyhow::Result<()> {
        let rig = Rig::load()?;
        const W: u32 = 1504;
        const H: u32 = 1032;
        let mut camera = capture::Camera::new(&rig, W, H, 1.)?;
        camera.view = crate::desktop::view(W, H, 2., 1.);
        camera.view.paper = wgpu::Color {
            r: 0.87,
            g: 0.94,
            b: 0.94,
            a: 1.,
        };
        let mut p = Pet::new(&rig, 987654321, camera.view.limits());
        p.brain.manual = true;
        p.brain.x = 0.;
        p.brain.enter(crate::brain::Action::Stand);
        for _ in 0..20 {
            p.step(&rig);
        }
        for language in Language::ALL {
            let mut menu = Menu::new(
                &camera.renderer,
                TextureFormat::Rgba8Unorm,
                &camera.view,
                2.,
                camera.view.screen(Vec2::new(0.3, 1.)),
                language,
                Outfit::Default,
            );
            menu.set_calendar(Calendar::at(2027, 1, 2, 0, 0, 0, 0));
            let appearance = Appearance::default();
            let save = |title: &str, frame: &[u8]| -> anyhow::Result<()> {
                if let Some(dir) = std::env::var_os("MIGU_OUT") {
                    capture::save(
                        std::path::Path::new(&dir).join(format!("{title}-{language:?}.png")),
                        W,
                        H,
                        frame,
                    )?;
                }
                Ok(())
            };
            let mut draw = |menu: &mut Menu, appearance: &Appearance| {
                camera.record(|renderer, enc, target, view| {
                    menu.paint(renderer, enc, target, view, appearance, &p.drawing);
                })
            };
            let button = |menu: &Menu, action| {
                let b = menu.items.iter().find(|b| b.action == action).unwrap();
                let layout = menu.active_layout();
                layout.origin + b.center() * layout.scale
            };
            let click = |menu: &mut Menu, action| {
                menu.moved(button(menu, action));
                assert_eq!(menu.click(true), None);
                assert_eq!(menu.click(false), Some(action));
            };
            let outfit = Action::Open(Page::Wardrobe);
            let size = Action::Open(Page::Sizes);
            let back = Action::Open(Page::Main);
            assert_eq!(
                menu.items.iter().map(|b| b.action).collect::<Vec<_>>(),
                [outfit, size, Action::SendHome]
            );
            assert!(!menu.advance(0.05, &rig, &p, 1.));
            save("menu", &draw(&mut menu, &appearance)?)?;
            assert!(menu.preview.is_none() && menu.thumbnails.is_none());
            menu.moved(Vec2::ZERO);
            assert_eq!(menu.click(true), Some(Action::Close));
            menu.moved(button(&menu, Action::SendHome));
            assert_eq!(menu.click(false), None);
            menu.click(true);
            menu.moved(button(&menu, outfit));
            assert_eq!(menu.click(false), None);
            save("hover", &draw(&mut menu, &appearance)?)?;
            click(&mut menu, Action::SendHome);
            click(&mut menu, size);
            menu.show(Page::Sizes);
            menu.moved(Vec2::ZERO);
            let sizes = draw(&mut menu, &appearance)?;
            save("sizes", &sizes)?;
            assert!(menu.preview.is_none() && menu.thumbnails.is_none());
            for percent in SIZES {
                let action = Action::Size(percent);
                let pos = (button(&menu, action) - Vec2::Y * 22.).as_uvec2();
                let i = (pos.y * W + pos.x) as usize * 4;
                assert_eq!(sizes[i + 1].saturating_sub(sizes[i]) > 25, percent == 100);
                click(&mut menu, action);
            }
            click(&mut menu, back);
            menu.show(Page::Main);
            menu.moved(Vec2::ZERO);
            let key = |menu: &mut Menu, k| menu.key(&Key::Named(k), false);
            key(&mut menu, NamedKey::ArrowDown);
            assert_eq!(key(&mut menu, NamedKey::Enter), Some(outfit));
            key(&mut menu, NamedKey::ArrowDown);
            assert_eq!(key(&mut menu, NamedKey::Enter), Some(size));
            menu.show(Page::Sizes);
            assert_eq!(key(&mut menu, NamedKey::Escape), Some(back));
            menu.show(Page::Main);
            click(&mut menu, outfit);
            menu.show(Page::Wardrobe);
            let layout = menu.layout;
            menu.moved(button(&menu, Action::Outfit(Outfit::Santa)));
            assert_eq!(menu.click(true), None);
            assert_eq!(menu.click(false), None);
            for _ in 0..8 {
                assert!(menu.advance(OPEN_TIME / 8. + 0.001, &rig, &p, 1.));
            }
            for action in [
                Action::Outfit(Outfit::Santa),
                Action::Outfit(Outfit::Sheep),
                Action::Close,
            ] {
                click(&mut menu, action);
            }
            key(&mut menu, NamedKey::Home);
            assert_eq!(menu.hot, Some(Action::Outfit(SKINS[0].0)));
            key(&mut menu, NamedKey::ArrowRight);
            assert_eq!(menu.hot, Some(Action::Outfit(SKINS[1].0)));
            key(&mut menu, NamedKey::End);
            assert_eq!(menu.hot, Some(Action::Outfit(SKINS.last().unwrap().0)));
            assert_eq!(key(&mut menu, NamedKey::Escape), Some(Action::Close));
            menu.moved(Vec2::ZERO);
            let frame = draw(&mut menu, &appearance)?;
            save("wardrobe", &frame)?;
            let pixel = |pos: Vec2| {
                let pos = pos.as_uvec2();
                let start = (pos.y * W + pos.x) as usize * 4;
                &frame[start..start + 4]
            };
            // Nothing from the old position or a drop shadow should be
            // visible below the panel. Its bottom edge is the last ink.
            let bottom = (layout.origin.y + SIZE.y * layout.scale).ceil() as usize;
            assert!(
                frame[bottom * W as usize * 4..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p == &frame[..4])
            );
            let center = layout.origin + (SOLES - Vec2::Y * 113.) * layout.scale;
            assert!((-150..150).any(|x| {
                let color = pixel(center + Vec2::X * x as f32);
                color[1].saturating_sub(color[0]) > 80
            }));
            // Check the turquoise hair or Santa red inside each thumbnail.
            for (outfit, channel) in [(Outfit::Default, 1), (Outfit::Santa, 0), (Outfit::Sheep, 1)]
            {
                let center = button(&menu, Action::Outfit(outfit))
                    - Vec2::Y * CAPTION_HEIGHT * 0.5 * layout.scale;
                let radius = (preview_side(layout.scale) * 0.45) as i32;
                let mut count = 0;
                for y in -radius..radius {
                    for x in -radius..radius {
                        let rgb = pixel(center + Vec2::new(x as f32, y as f32));
                        if rgb[channel].saturating_sub(rgb[1 - channel]) > 80 {
                            count += 1;
                        }
                    }
                }
                assert!(
                    count > radius * radius / 6,
                    "{language:?} {outfit:?} has only {count} colored pixels"
                );
            }
            menu.dismiss();
            assert!(!menu.contains(button(&menu, Action::Close)));
            assert_eq!(menu.click(true), None);
            assert_eq!(menu.key(&Key::Named(NamedKey::Enter), false), None);
            assert!(menu.advance(0.04, &rig, &p, 1.));
            assert!(!menu.finished());
            for _ in 0..11 {
                menu.advance(0.04, &rig, &p, 1.);
            }
            assert!(menu.finished());
        }
        Ok(())
    }

    #[test]
    fn catalog_has_one_label_per_skin_and_tiles_clip_to_the_list() {
        for language in Language::ALL {
            assert_eq!(language.strings().outfits.len(), SKINS.len());
        }
        let grid = Grid::new(SKINS.len(), 0);
        assert_eq!(grid.position(1), GRID + Vec2::X * (CELL.x + grid::GAP));
        let layout = Layout {
            origin: Vec2::ZERO,
            scale: 1.,
        };
        let tile = Button {
            action: Action::Outfit(Outfit::Santa),
            at: GRID - Vec2::Y * 50.,
            size: CELL,
        };
        assert_eq!(
            layout.hit(GRID + Vec2::splat(5.), &[tile]),
            Some(tile.action)
        );
        assert_eq!(layout.hit(GRID + Vec2::new(8., -1.), &[tile]), None);
    }
}
