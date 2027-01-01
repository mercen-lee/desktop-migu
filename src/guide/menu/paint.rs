use super::{
    Action, CAPTION_HEIGHT, COLUMN, GRID, GRID_SIZE, Layout, Menu, PAD, POPUP, Page, SIZE, SKINS,
    SOLES, STAGE_SIZE, TITLE_Y, preview_side,
};
use crate::{
    bitmap,
    brain::ease,
    guide::{
        CAPACITY, Caption, FLOOR, HOVER, INK, MINT, OUTLINE, PALE, Pen, RADIUS, SOFT_INK,
        STAGE_LIGHT, Shape, WHITE,
    },
    render::{Drawing, Renderer, View},
    settings::{Appearance, SIZES},
    text::{self, Weight},
};
use glam::{Vec2, vec2};
use wgpu::{CommandEncoder, LoadOp, TextureFormat, TextureView};

// Her own ink outlines the panel and whatever is chosen, so the panel holds
// its edge over a white window without a shadow.
const TEAL: [f32; 3] = [0.015, 0.395, 0.395];
const HINT: [f32; 3] = [0.54, 0.51, 0.515];

struct Panel<'a> {
    layout: Layout,
    labels: &'a [Caption],
    pen: Pen,
}

impl Panel<'_> {
    fn point(&self, p: Vec2) -> Vec2 {
        self.layout.origin + self.layout.scale * p
    }

    fn rect(
        &mut self,
        at: Vec2,
        size: Vec2,
        radius: f32,
        color: [f32; 3],
        stroke: Option<[f32; 3]>,
    ) {
        let lo = self.point(at);
        let hi = self.point(at + size);
        let scale = self.layout.scale;
        self.pen.shapes.push(Shape {
            rect: [lo.x, lo.y, hi.x, hi.y],
            fill: self.pen.color(color),
            line: self.pen.color(stroke.unwrap_or(color)),
            style: [
                radius * scale,
                if stroke.is_some() { 1.8 * scale } else { 0. },
                0.,
                0.,
            ],
            extra: [0.; 4],
        });
    }

    /// One zone of the panel. Neighbors share an edge on whole pixels, so
    /// nothing shines through while the panel fades. The outline hides the rim.
    fn zone(&mut self, lo: Vec2, hi: Vec2, color: [f32; 3], square: [f32; 4]) {
        let inset = |p: Vec2| p.clamp(Vec2::splat(OUTLINE * 0.5), SIZE - OUTLINE * 0.5);
        let (lo, hi) = (self.point(inset(lo)).round(), self.point(inset(hi)).round());
        self.pen.shapes.push(Shape {
            rect: [lo.x, lo.y, hi.x, hi.y],
            fill: self.pen.color(color),
            line: self.pen.color(color),
            style: [(RADIUS - OUTLINE * 0.5) * self.layout.scale, 0., 0., 0.],
            extra: square,
        });
    }

    fn ring(&mut self, at: Vec2, size: Vec2, radius: f32, width: f32, color: [f32; 3]) {
        let (lo, hi) = (self.point(at), self.point(at + size));
        let scale = self.layout.scale;
        self.pen.shapes.push(Shape {
            rect: [lo.x, lo.y, hi.x, hi.y],
            fill: [0.; 4],
            line: self.pen.color(color),
            style: [radius * scale, width * scale, 0., 0.],
            extra: [0.; 4],
        });
    }

    fn focus(&mut self, at: Vec2, size: Vec2, radius: f32) {
        self.ring(at - 4., size + 8., radius + 4., 2., TEAL);
    }

    fn label(&mut self, index: usize, at: Vec2, centered: bool, color: [f32; 3]) {
        let c = self.labels[index];
        let at = self.point(at);
        let x = if centered {
            at.x - c.size[0] as f32 * 0.5
        } else {
            at.x
        };
        self.pen.caption(
            c,
            x,
            at.y + c.baseline as f32 - c.size[1] as f32 * 0.5,
            color,
        );
    }

    fn path(&mut self, origin: Vec2, points: &[(f32, f32)], width: f32, color: [f32; 3]) {
        let p = |(x, y)| self.layout.origin + (origin + vec2(x, y)) * self.layout.scale;
        for pair in points.windows(2) {
            self.pen
                .segment(p(pair[0]), p(pair[1]), width * self.layout.scale, color);
        }
    }

    fn icon(&mut self, at: Vec2, action: Action, color: [f32; 3]) {
        let mut stroke = |path: &[(f32, f32)]| self.path(at, path, 1.8, color);
        match action {
            Action::Open(Page::Wardrobe) => {
                stroke(&[
                    (-2.7, -6.),
                    (-2., -7.5),
                    (0., -8.),
                    (2., -7.5),
                    (2.7, -6.),
                    (2.5, -4.),
                    (0., -2.),
                    (0., -0.5),
                ]);
                stroke(&[
                    (0., -0.5),
                    (9., 5.),
                    (9., 6.5),
                    (-9., 6.5),
                    (-9., 5.),
                    (0., -0.5),
                ]);
            }
            Action::Open(Page::Sizes) => {
                stroke(&[(-7., 1.), (-7., 7.), (-1., 7.)]);
                stroke(&[(1., -7.), (7., -7.), (7., -1.)]);
                stroke(&[(-7., 7.), (7., -7.)]);
            }
            Action::SendHome => {
                stroke(&[(-8., -0.5), (0., -7.), (8., -0.5)]);
                stroke(&[
                    (-6., -2.),
                    (-6., 7.),
                    (-1.8, 7.),
                    (-1.8, 2.),
                    (1.8, 2.),
                    (1.8, 7.),
                    (6., 7.),
                    (6., -2.),
                ]);
            }
            _ => {}
        }
    }
}

impl Menu {
    fn paint_popup(
        &mut self,
        renderer: &Renderer,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        view: &View,
        appearance: &Appearance,
    ) {
        let layout = self.popup;
        let scale = layout.scale;
        if self.guide.sheet.is_none() {
            let language = self.guide.language;
            let labels = language.strings();
            let line = |s: &str| text::line(language, Weight::Medium, 16. * scale, s);
            let lines = if self.choosing_size() {
                let mut lines = vec![text::line(language, Weight::Bold, 16. * scale, labels.size)];
                lines.extend(SIZES.map(|s| line(&format!("{s}%"))));
                lines
            } else {
                [labels.outfit, labels.size, labels.remove].map(line).into()
            };
            self.guide.sheet = Some(self.guide.letter(&renderer.d, &renderer.q, scale, lines));
        }
        let mut panel = Panel {
            layout,
            labels: &self.guide.sheet.as_ref().unwrap().captions,
            pen: Pen {
                shapes: Vec::with_capacity(36),
                opacity: 1.,
            },
        };
        panel.rect(Vec2::ZERO, POPUP, 16., WHITE, Some(INK));
        if self.page == Page::Main {
            panel.rect(vec2(16., 91.5), vec2(POPUP.x - 32., 1.), 0., HOVER, None);
        }
        for (i, b) in self.items.iter().enumerate() {
            let center = b.center();
            let hot = self.hot == Some(b.action);
            let selected = b.action == Action::Size(appearance.size_percent);
            if selected {
                panel.rect(b.at, b.size, 9., MINT, Some(INK));
            } else if hot {
                let fill = if self.pressed == self.hot {
                    FLOOR
                } else {
                    STAGE_LIGHT
                };
                panel.rect(b.at, b.size, 9., fill, None);
            } else if matches!(b.action, Action::Size(_)) {
                panel.rect(b.at, b.size, 9., PALE, None);
            }
            let color = if hot { TEAL } else { SOFT_INK };
            if self.page == Page::Main {
                panel.icon(vec2(29., center.y), b.action, color);
                panel.label(i, vec2(51., center.y), false, INK);
                if matches!(b.action, Action::Open(_)) {
                    panel.path(
                        vec2(POPUP.x - 27., center.y),
                        &[(-2., -4.), (2., 0.), (-2., 4.)],
                        1.8,
                        color,
                    );
                }
            } else {
                if b.action == Action::Open(Page::Main) {
                    panel.path(
                        vec2(27., center.y),
                        &[(2., -5.), (-3., 0.), (2., 5.)],
                        2.,
                        color,
                    );
                }
                panel.label(i, center, true, INK);
            }
            if hot && self.keyboard {
                panel.ring(b.at, b.size, 9., 2., TEAL);
            }
        }
        self.guide.upload(&renderer.q, view.size, &panel.pen);
        let mut pass = crate::render::pass(encoder, target, LoadOp::Load);
        self.guide.draw(&mut pass, 0..panel.pen.shapes.len() as u32);
    }

    fn prepare(&mut self, renderer: &Renderer) {
        let scale = self.layout.scale;
        let language = self.guide.language;
        let labels = language.strings();
        let line = |s: &str, size, weight| text::line(language, weight, size * scale, s);
        let visible = self.grid.visible();
        if self.guide.sheet.is_none() {
            let mut lines = vec![line(labels.outfit, 20., Weight::Bold)];
            lines.extend(visible.clone().map(|i| {
                let name = labels.outfits[i];
                let label = line(name, 14., Weight::Medium);
                let width = (self.grid.cell().x - 10.) * scale;
                if label.width as f32 > width {
                    line(name, 14. * width / label.width as f32, Weight::Medium)
                } else {
                    label
                }
            }));
            self.guide.sheet = Some(self.guide.letter(&renderer.d, &renderer.q, scale, lines));
        }
        if self.thumbnails.is_none() {
            let side = preview_side(scale) as u32;
            let mut pixels = Vec::new();
            for i in visible.clone() {
                pixels.extend(
                    bitmap::square(SKINS[i].1, side as usize).expect("embedded skin preview"),
                );
            }
            self.thumbnails = Some(self.guide.bind(
                &renderer.d,
                &renderer.q,
                TextureFormat::Rgba8Unorm,
                side,
                side * visible.len() as u32,
                &pixels,
            ));
        }
    }

    pub fn paint(
        &mut self,
        renderer: &mut Renderer,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        view: &View,
        appearance: &Appearance,
        drawing: &Drawing,
    ) {
        if self.page != Page::Wardrobe {
            renderer.paint(encoder, target, view, drawing);
            if !self.closing {
                self.paint_popup(renderer, encoder, target, view, appearance);
            }
            return;
        }
        let mut preview = self.jump_view(view, drawing, appearance.zoom());
        if let Some(window) = &self.window {
            preview = window.project(&preview);
        }
        self.paint_panel(renderer, encoder, target, &preview, appearance);
        renderer.paint_over(encoder, target, &preview, self.pose(drawing));
    }

    // While she crosses the edge of the native window, the desktop supplies
    // the part outside it. Once she lands, leave no pet behind on the desktop.
    pub fn paint_jump(
        &self,
        renderer: &mut Renderer,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        view: &View,
        appearance: &Appearance,
        drawing: &Drawing,
    ) {
        if self.jumping() {
            let jump = self.jump_view(view, drawing, appearance.zoom());
            renderer.paint(encoder, target, &jump, self.pose(drawing));
        } else {
            crate::render::pass(encoder, target, LoadOp::Clear(view.paper));
        }
    }

    fn paint_panel(
        &mut self,
        renderer: &Renderer,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        view: &View,
        appearance: &Appearance,
    ) {
        self.prepare(renderer);
        let mut layout = self.layout;
        let arrival = ease(self.progress, 0.08, 0.54);
        layout.origin.y += 16. * (1. - arrival) * layout.scale;
        let mut panel = Panel {
            layout,
            labels: &self.guide.sheet.as_ref().unwrap().captions,
            pen: Pen {
                shapes: Vec::with_capacity(CAPACITY),
                opacity: ease(self.progress, 0.1, 0.66),
            },
        };
        let edge = STAGE_SIZE.x;
        let floor = SOLES.y - 16.;
        panel.zone(Vec2::ZERO, vec2(edge, floor), STAGE_LIGHT, [0., 1., 1., 1.]);
        panel.zone(vec2(0., floor), vec2(edge, SIZE.y), FLOOR, [1., 1., 0., 1.]);
        panel.zone(vec2(edge, 0.), SIZE, WHITE, [1., 0., 1., 0.]);
        panel.ring(Vec2::ZERO, SIZE, RADIUS, OUTLINE, INK);
        panel.pen.opacity = ease(self.progress, 0.44, 0.85);
        panel.label(0, vec2(COLUMN, TITLE_Y), false, INK);
        let close = self.items.last().unwrap();
        let hot = self.hot == Some(Action::Close);
        panel
            .pen
            .cross(panel.point(close.center()), layout.scale, hot);
        if hot && self.keyboard {
            panel.focus(close.at, close.size, 17.);
        }
        if let Some((y, height)) = self.grid.thumb() {
            let x = GRID.x + GRID_SIZE.x + (PAD - 5.) * 0.5;
            panel.rect(vec2(x, GRID.y), vec2(5., GRID_SIZE.y), 2.5, PALE, None);
            let color = if self.grid.dragging() { INK } else { HINT };
            panel.rect(vec2(x, y), vec2(5., height), 2.5, color, None);
        }
        // The list has its own clip, including labels and checks on partial rows.
        let first_tile = panel.pen.shapes.len() as u32;
        let cell = self.grid.cell();
        let visible = self.grid.visible();
        for (slot, i) in visible.clone().enumerate() {
            let at = self.grid.position(i);
            let outfit = SKINS[i].0;
            let selected = outfit == appearance.outfit;
            let hot = self.hot == Some(Action::Outfit(outfit));
            let color = if selected {
                STAGE_LIGHT
            } else if hot {
                HOVER
            } else {
                PALE
            };
            panel.rect(at, cell, 14., color, selected.then_some(INK));
            panel.label(
                1 + slot,
                at + vec2(cell.x * 0.5, cell.y - 19.),
                true,
                if selected || hot { INK } else { SOFT_INK },
            );
            if hot && self.keyboard {
                panel.focus(at, cell, 14.);
            }
        }
        let first_image = panel.pen.shapes.len() as u32;
        let side = preview_side(self.layout.scale);
        for (slot, i) in visible.enumerate() {
            let image =
                panel.point(self.grid.position(i) + (cell - Vec2::Y * CAPTION_HEIGHT) * 0.5);
            let lo = (image - side * 0.5).round();
            panel.pen.shapes.push(Shape {
                rect: [lo.x, lo.y, lo.x + side, lo.y + side],
                fill: panel.pen.color(WHITE),
                line: [0.; 4],
                style: [0., 0., 4., 0.],
                extra: [0., side * slot as f32, 0., 0.],
            });
        }
        self.guide.upload(&renderer.q, view.size, &panel.pen);
        let mut pass = crate::render::pass(encoder, target, LoadOp::Clear(view.paper));
        self.guide.draw(&mut pass, 0..first_tile);
        let limit = glam::UVec2::from_array(view.size);
        let lo = panel.point(GRID - 4.).round().as_uvec2().min(limit);
        let hi = panel
            .point(GRID + GRID_SIZE + 4.)
            .round()
            .as_uvec2()
            .min(limit);
        if hi.cmpgt(lo).all() {
            pass.set_scissor_rect(lo.x, lo.y, hi.x - lo.x, hi.y - lo.y);
            self.guide.draw(&mut pass, first_tile..first_image);
            pass.set_bind_group(0, self.thumbnails.as_ref().unwrap(), &[]);
            pass.draw(0..4, first_image..panel.pen.shapes.len() as u32);
        }
    }
}
