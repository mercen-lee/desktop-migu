//! The number moves with the pet. Fireworks open in the sky and stay
//! there even when the user picks her up or moves her window.
use super::{Guide, INK, MINT, Pen, ROSE, WHITE};
use crate::{
    brain::{beat, ease},
    new_year::{BURSTS, seconds_left},
    render::{Drawing, Renderer, View},
    strings::Language,
    text::{self, Weight},
};
use glam::{Vec2, vec2};
use std::f32::consts::TAU;
use wgpu::{CommandEncoder, LoadOp, TextureView};

const GOLD: [f32; 3] = [1., 0.72, 0.23];

#[derive(Default)]
pub struct Show {
    pub ms: i32,
    guide: Option<Guide>,
    sky: Option<Vec2>,
}

impl Show {
    pub fn paint(
        &mut self,
        renderer: &Renderer,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        view: &View,
        drawing: &Drawing,
    ) {
        let guide = self.guide.get_or_insert_with(|| {
            Guide::new(&renderer.d, target.texture().format(), Language::system())
        });
        let screen = Vec2::from_array(view.size.map(|x| x as f32));
        let u = (view.scale / 104.)
            .clamp(0.7, 5.)
            .min(screen.min_element() / 155.);
        if guide.sheet.as_ref().is_none_or(|s| s.dpi != u) {
            let lines = (1..=10)
                .map(|n| text::line(guide.language, Weight::Bold, 32. * u, &format!("{n}!")))
                .collect();
            guide.sheet = Some(guide.letter(&renderer.d, &renderer.q, u, lines));
        }
        let (lo, hi) = drawing.bounds();
        let center = view.screen((lo + hi) * 0.5);
        let mut pen = Pen {
            shapes: Vec::with_capacity(super::CAPACITY),
            opacity: 1.,
        };
        if self.ms >= 0 {
            let sky = *self.sky.get_or_insert(vec2(center.x, view.screen(hi).y));
            let inset = Vec2::splat(71. * u);
            for (delay, (x, y, tint)) in BURSTS.into_iter().zip([
                (-112., -65., ROSE),
                (121., -79., MINT),
                (-82., -116., GOLD),
                (107., -41., ROSE),
                (-121., -50., MINT),
            ]) {
                let at = (sky + vec2(x, y) * u).clamp(inset, screen - inset);
                pen.firework(at, (self.ms - delay) as f32 * 0.001, u, tint);
            }
        } else {
            // A thin white keyline keeps the count legible on dark wallpaper.
            // The last call disappears on the very first frame of fireworks.
            let caption = guide.sheet.as_ref().unwrap().captions[seconds_left(self.ms) - 1];
            let size = Vec2::from_array(caption.size.map(|x| x as f32));
            let mut at = countdown_position(view, center, lo, hi, size, 1.65 * u);
            let phase = self.ms.rem_euclid(1000) as f32 * 0.001;
            at.y += caption.baseline as f32 - 3.5 * u * beat(phase, 0., 0.17, 0.43);
            for i in 0..12 {
                let p = at + Vec2::from_angle(i as f32 * TAU / 12.) * (1.95 * u);
                pen.caption(caption, p.x, p.y, WHITE);
            }
            pen.caption(caption, at.x, at.y, INK);
        }
        if pen.shapes.is_empty() {
            return;
        }
        guide.upload(&renderer.q, view.size, &pen);
        let mut pass = crate::render::pass(encoder, target, LoadOp::Load);
        guide.draw(&mut pass, 0..pen.shapes.len() as u32);
    }
}

impl Pen {
    fn firework(&mut self, at: Vec2, t: f32, u: f32, tint: [f32; 3]) {
        if !(0.0..1.28).contains(&t) {
            return;
        }
        // Every other spark belongs to a smaller, warm inner ring.
        // Drag slows the outward motion as gravity bends the trails down.
        let spread = |age: f32| 1. - (-3.85 * age.max(0.)).exp();
        let radius = spread(t);
        let tail = spread(t - 0.12);
        let center = at + Vec2::Y * (16. * t * t * u);
        let fade = 1. - ease(t, 0.48, 1.28);
        self.opacity = 1. - ease(t, 0., 0.22);
        self.dot(center, (6. + 14. * t) * u, GOLD);
        for i in 0..20 {
            let angle = TAU * i as f32 / 20. + tint[0];
            let (r, color) = if i % 2 == 0 { (62., tint) } else { (39., GOLD) };
            let ray = Vec2::from_angle(angle) * (r + 3. * (angle * 7.).sin()) * u;
            let tip = center + ray * radius;
            let from = center + ray * tail - Vec2::Y * (3.2 * t * u);
            self.opacity = fade;
            self.segment(from, tip, (3.7 - 1.9 * t) * u, color);
            self.opacity = fade * ease(t, 0.1, 0.27) * (0.62 + 0.38 * (angle * 3. + t * 15.).sin());
            self.dot(center + ray * (radius * 0.72), 1.7 * u, color);
        }
    }
}

fn countdown_position(
    view: &View,
    head: Vec2,
    bottom: Vec2,
    top: Vec2,
    size: Vec2,
    dpi: f32,
) -> Vec2 {
    let screen = Vec2::from_array(view.size.map(|n| n as f32));
    let inset = Vec2::splat(4. * dpi);
    let gap = 8. * dpi;
    let mut at = vec2(head.x - size.x * 0.5, view.screen(top).y - size.y - gap);
    // Near the ceiling keep the face clear. Prefer the open side of the
    // head, then the space below her on a narrow screen.
    if at.y < inset.y {
        let right = view.screen(top).x + gap;
        let left = view.screen(bottom).x - gap - size.x;
        if right + size.x <= screen.x - inset.x || left >= inset.x {
            at = vec2(
                if right + size.x <= screen.x - inset.x {
                    right
                } else {
                    left
                },
                head.y - size.y * 0.5,
            );
        } else {
            at.y = view.screen(bottom).y + gap;
        }
    }
    at.clamp(inset, (screen - size - inset).max(inset)).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_numbers_avoid_the_head_at_the_top_and_stay_in_the_work_area() {
        let view = View::new(512, 400, 1.);
        for x in [0., 200., 400.] {
            for y in [1., 180.] {
                let bottom = view.world(vec2(x, y + 120.));
                let top = view.world(vec2(x + 112., y));
                for width in [48., 240.] {
                    let size = vec2(width, 24.);
                    let p =
                        countdown_position(&view, vec2(x + 56., y + 40.), bottom, top, size, 1.);
                    let end = p + size;
                    assert!(p.cmpge(Vec2::splat(4.)).all() && end.cmple(vec2(508., 396.)).all());
                    assert!(end.y < y || p.y > y + 120. || end.x < x || p.x > x + 112.);
                }
            }
        }
    }
}
