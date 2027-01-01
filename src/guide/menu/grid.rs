//! Geometry and scrolling for the wardrobe catalog.

use glam::{Vec2, vec2};

// Two outfits fill the row by themselves. More of them add a column first,
// and then scroll.
pub(super) const COLUMNS: usize = if super::SKINS.len() < 3 { 2 } else { 3 };
pub(super) const CELL: Vec2 = Vec2::new(if COLUMNS == 2 { 136. } else { 120. }, 142.);
pub(super) const GAP: f32 = 10.;
pub(super) const STRIDE: f32 = CELL.y + GAP;
pub(super) const GRID: Vec2 = Vec2::new(super::COLUMN, 94.);
const fn viewport_height(count: usize) -> f32 {
    if count <= COLUMNS {
        CELL.y
    } else {
        CELL.y + STRIDE
    }
}
pub(super) const GRID_SIZE: Vec2 = Vec2::new(
    COLUMNS as f32 * STEP - GAP,
    viewport_height(super::SKINS.len()),
);
const STEP: f32 = CELL.x + GAP;
const BAR_LEFT: f32 = GRID.x + GRID_SIZE.x;
const BAR_RIGHT: f32 = BAR_LEFT + 16.;
const MIN_THUMB: f32 = 28.;

pub(super) struct Grid {
    pub(super) count: usize,
    offset: f32,
    dragging: Option<f32>,
}

impl Grid {
    pub(super) fn new(count: usize, selected: usize) -> Self {
        let mut grid = Self {
            count,
            offset: 0.,
            dragging: None,
        };
        grid.reveal(selected.min(count.saturating_sub(1)));
        grid
    }

    fn height(&self) -> f32 {
        viewport_height(self.count)
    }

    pub(super) fn visible(&self) -> std::ops::Range<usize> {
        let first_row = (self.offset / STRIDE).floor() as usize;
        first_row * COLUMNS..((first_row + 3) * COLUMNS).min(self.count)
    }

    // Share the full row while only two outfits are available. The panel
    // and its preview stay put when the third one unlocks.
    pub(super) fn cell(&self) -> Vec2 {
        let columns = self.count.clamp(1, COLUMNS);
        vec2((GRID_SIZE.x + GAP) / columns as f32 - GAP, CELL.y)
    }

    pub(super) fn position(&self, index: usize) -> Vec2 {
        let column = index % COLUMNS;
        let row = index / COLUMNS;
        GRID + vec2(
            column as f32 * (self.cell().x + GAP),
            row as f32 * STRIDE - self.offset,
        )
    }

    pub(super) fn scroll(&mut self, distance: f32) -> bool {
        self.set_offset(self.offset + distance)
    }

    pub(super) fn reveal(&mut self, index: usize) -> bool {
        if index >= self.count {
            return false;
        }
        let top = (index / COLUMNS) as f32 * STRIDE;
        let bottom = top + CELL.y;
        if top < self.offset {
            self.set_offset(top)
        } else if bottom > self.offset + self.height() {
            self.set_offset(bottom - self.height())
        } else {
            false
        }
    }

    pub(super) fn contains(&self, point: Vec2) -> bool {
        point.x >= GRID.x
            && point.x < BAR_RIGHT
            && point.y >= GRID.y
            && point.y < GRID.y + self.height()
    }

    pub(super) fn thumb(&self) -> Option<(f32, f32)> {
        let content = self.content_height();
        (content > self.height()).then(|| {
            let height = (self.height() * self.height() / content).max(MIN_THUMB);
            let travel = self.height() - height;
            let top = GRID.y + travel * self.offset / self.max_offset();
            (top, height)
        })
    }

    pub(super) fn begin_drag(&mut self, point: Vec2) -> bool {
        if !self.contains(point) || point.x < BAR_LEFT {
            return false;
        }
        let Some((top, height)) = self.thumb() else {
            return false;
        };
        if point.y < top || point.y > top + height {
            self.set_from_thumb(point.y - height * 0.5);
        }
        let (top, _) = self.thumb().expect("scrollbar stays visible");
        self.dragging = Some((point.y - top).clamp(0., height));
        true
    }

    pub(super) fn dragging(&self) -> bool {
        self.dragging.is_some()
    }

    pub(super) fn drag(&mut self, y: f32) -> bool {
        let Some(anchor) = self.dragging else {
            return false;
        };
        self.set_from_thumb(y - anchor)
    }

    pub(super) fn end_drag(&mut self) {
        self.dragging = None;
    }

    fn rows(&self) -> usize {
        self.count.div_ceil(COLUMNS)
    }

    fn content_height(&self) -> f32 {
        self.rows().saturating_sub(1) as f32 * STRIDE + CELL.y
    }

    fn max_offset(&self) -> f32 {
        (self.content_height() - self.height()).max(0.)
    }

    fn set_offset(&mut self, offset: f32) -> bool {
        let offset = offset.clamp(0., self.max_offset());
        let changed = self.offset != offset;
        self.offset = offset;
        changed
    }

    fn set_from_thumb(&mut self, top: f32) -> bool {
        let Some((_, height)) = self.thumb() else {
            return false;
        };
        let travel = self.height() - height;
        let normalized = ((top - GRID.y) / travel).clamp(0., 1.);
        self.set_offset(normalized * self.max_offset())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_catalog_needs_no_scrollbar() {
        let grid = Grid::new(2, 0);
        assert_eq!(grid.offset, 0.);
        assert_eq!(grid.visible(), 0..2);
        assert_eq!(grid.thumb(), None);
        assert_eq!(grid.position(1).x + grid.cell().x, GRID.x + GRID_SIZE.x);
    }

    #[test]
    fn scrolling_keeps_complete_rows_nearby() {
        let mut grid = Grid::new(17, 0);
        assert_eq!(grid.visible(), 0..3 * COLUMNS);
        assert!(grid.scroll(STRIDE * 1.5));
        assert_eq!(grid.visible(), COLUMNS..4 * COLUMNS);
        assert!(grid.reveal(16));
        assert!(grid.position(16).y + CELL.y <= GRID.y + grid.height() + 0.01);
        assert!(grid.position(16).y >= GRID.y - 0.01);
    }

    #[test]
    fn thumb_drag_clamps_at_both_ends() {
        let mut grid = Grid::new(20, 0);
        let (top, height) = grid.thumb().unwrap();
        assert!(grid.begin_drag(vec2(BAR_LEFT + 2., top + height * 0.5)));
        assert!(grid.dragging());
        assert!(grid.drag(GRID.y + grid.height() + 500.));
        assert!((grid.offset - grid.max_offset()).abs() < 0.01);
        assert!(grid.drag(-500.));
        assert_eq!(grid.offset, 0.);
        grid.end_drag();
        assert!(!grid.dragging());
    }
}
