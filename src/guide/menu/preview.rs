//! A fitting-room performance shares the rig and renderer with the original
//! pet. Her desktop action, supporting ledge and gesture history stay intact.
use crate::{
    brain::{Action, DT, beat, ease, wrap},
    pet::Pet,
    physics::{H, SUBSTEPS},
    rig::Rig,
};
use glam::Vec2;
use std::f32::consts::TAU;

const SPIN_TIME: f32 = 1.2;

pub(super) struct Preview {
    pub pet: Pet,
    bank: f32,
    turn: f32,
    start_yaw: f32,
    return_angle: Option<f32>,
    pointer: Option<Vec2>,
}

impl Preview {
    pub fn new(rig: &Rig, desktop: &Pet) -> Self {
        let mut pet = Pet::new(rig, desktop.frame + 1, Vec2::splat(4.));
        pet.brain.manual = true;
        pet.brain.enter(Action::Stand);
        pet.drawing.copy_pose(&desktop.drawing);
        Self {
            pet,
            bank: 0.,
            turn: 1.,
            start_yaw: 0.,
            return_angle: None,
            pointer: None,
        }
    }

    pub fn start_turn(&mut self) {
        // A quick second choice continues from the current angle, without
        // snapping to the front or queuing a string of extra revolutions.
        self.start_yaw = wrap(self.pet.brain.yaw);
        self.turn = 0.;
        self.bank = 0.;
    }

    pub fn ready_to_dress(&self) -> bool {
        // The coat and hat appear together as her back faces the camera.
        self.turn >= 0.35
    }

    pub fn advance(
        &mut self,
        elapsed: f32,
        rig: &Rig,
        desktop: &Pet,
        progress: f32,
        pointer: Option<Vec2>,
    ) -> bool {
        if self.pointer != pointer {
            self.pointer = pointer;
            if let Some(offset) = pointer {
                self.pet
                    .brain
                    .pointer_event(Vec2::new(0., 1.08) + offset, Vec2::ZERO);
            } else {
                self.pet.brain.pointer = None;
            }
        }
        self.bank += elapsed;
        // Move on every display frame during the jump. At rest the original
        // drawing rate is enough, and a pointer event never advances the clock.
        let moving = progress < 1. || self.turn < 1.;
        let interval = if moving { H } else { DT };
        if self.bank + 1e-6 < interval {
            return false;
        }
        let mut steps = ((self.bank + 1e-6) / H) as usize;
        self.bank -= steps as f32 * H;
        while steps > 0 {
            let n = steps.min(SUBSTEPS);
            steps -= n;
            if progress == 1. {
                self.turn = (self.turn + n as f32 * H / SPIN_TIME).min(1.);
            }
            let b = &self.pet.brain;
            let idle = 0.06 + 0.065 * (b.clock * 1.7).sin() + b.look.x * 0.21;
            // Wind up in the other direction, whirl, then hold the new look
            // long enough to see the smile before settling back to idle.
            let t = ease(self.turn, 0.11, 0.60);
            let yaw = self.start_yaw * (1. - t) + (TAU + idle * ease(self.turn, 0.76, 1.)) * t
                - 0.26 * beat(self.turn, 0., 0.11, 0.28)
                + 0.16 * beat(self.turn, 0.49, 0.61, 0.78);
            let mut delta = wrap(yaw - desktop.brain.yaw);
            if progress < 1. && self.turn > 0. && self.turn < 1. {
                // If dismissed mid-whirl, carry the momentum through the
                // descent. Lock the arc once, even if the cursor moves.
                delta = *self.return_angle.get_or_insert_with(|| {
                    if (0.21..0.52).contains(&self.turn) && delta > 0. {
                        delta - TAU
                    } else {
                        delta
                    }
                });
            }
            self.pet
                .wardrobe_step(rig, desktop, progress, delta, self.turn, n);
        }
        if progress < 0.24 {
            self.match_desktop(desktop, progress);
        }
        true
    }

    // Hair and fabric carry independent spring histories. At each end of
    // the flight, match the actual published mesh, including a live roll.
    // Only the drawing changes, never the solver or the original pet.
    fn match_desktop(&mut self, desktop: &Pet, progress: f32) {
        let source = &desktop.drawing;
        let target = &mut self.pet.drawing;
        let (lo, hi) = source.bounds();
        let (a, b) = target.bounds();
        let weight = 1. - ease(progress, 0., 0.24);
        let scale = Vec2::new(1., 1. - 0.05 * beat(progress, 0., 0.085, 0.2));
        for (p, q) in target.points.iter_mut().zip(&source.points) {
            let local = source.screen_point(q.truncate()) - (lo + hi) * 0.5;
            *p = p.lerp(((a + b) * 0.5 + local * scale).extend(q.z), weight);
        }
        let (lo, hi) = crate::rig::bounds(&target.points);
        target.finish_pose(lo, hi);
        target.speech = source.speech * weight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop,
        guide::menu::{Layout, STAGE, STAGE_SIZE},
        rig::Outfit,
    };

    #[test]
    fn a_mid_turn_exit_continues_forward_to_the_original_lying_pose() -> anyhow::Result<()> {
        let rig = Rig::for_outfit(Outfit::Santa)?;
        let view = desktop::view(1300, 880, 1.2, 1.5);
        let mut pet = Pet::new(&rig, 42, view.limits());
        pet.brain.manual = true;
        pet.brain.x = view.limits().x - 1.05;
        pet.brain.enter(Action::Lie);
        for _ in 0..25 {
            pet.step(&rig);
        }
        let bounds = pet.drawing.bounds();
        let layout = Layout::new(&view, 1.2, view.screen((bounds.0 + bounds.1) * 0.5));
        let mut preview = Preview::new(&rig, &pet);
        for i in 1..=30 {
            preview.advance(1. / 60., &rig, &pet, i as f32 / 30., None);
        }
        preview.start_turn();
        for _ in 0..22 {
            preview.advance(1. / 60., &rig, &pet, 1., None);
        }
        let mut prev = preview.pet.brain.yaw;
        for i in (0..28).rev() {
            let progress = (i as f32 / 28.).max(0.001);
            preview.advance(1. / 60., &rig, &pet, progress, None);
            let yaw = preview.pet.brain.yaw;
            let step = wrap(yaw - prev);
            assert!(
                (-0.001..0.48).contains(&step),
                "turn reversed or jumped: {step}"
            );
            prev = yaw;
            let pose = &preview.pet.drawing;
            let camera = layout.pet_view(&view, bounds, pose.bounds(), 1.5, progress);
            for corner in [pose.bounds().0, pose.bounds().1] {
                let p = camera.screen(corner);
                assert!(p.x >= -0.01 && p.x <= 1300.01 && p.y >= -0.01 && p.y <= 880.01);
            }
            if i == 0 {
                for (a, b) in pose.points.iter().zip(&pet.drawing.points) {
                    let original = view.screen(pet.drawing.screen_point(b.truncate()));
                    assert!(camera.screen(a.truncate()).distance(original) < 0.1);
                }
            }
        }
        assert_eq!(pet.drawing.bounds(), bounds);
        Ok(())
    }

    #[test]
    fn changing_both_ways_keeps_the_pleats_together_during_the_kick() -> anyhow::Result<()> {
        use crate::rig::{BOOTS, SKIRT};
        let base = Rig::load()?;
        let santa = Rig::for_outfit(Outfit::Santa)?;
        let mut rig = &base;
        let mut desktop = Pet::new(rig, 37, Vec2::splat(4.));
        let mut preview = Preview::new(rig, &desktop);
        for frame in 1..=30 {
            preview.advance(1. / 60., rig, &desktop, frame as f32 / 30., None);
        }
        for target in [&santa, &base] {
            preview.start_turn();
            let mut lifted = false;
            for _ in 0..75 {
                preview.advance(1. / 60., rig, &desktop, 1., None);
                if preview.ready_to_dress() && rig.outfit != target.outfit {
                    rig = target;
                    desktop.change_outfit(rig);
                    preview.pet.change_outfit(rig);
                }
                // A collision-free skirt can still stretch over the vest.
                // Allow small shifts at the seams where vertices nearly coincide.
                let points = &preview.pet.drawing.points;
                for tri in rig.indices[rig.parts[SKIRT].indices.clone()]
                    .as_chunks::<3>()
                    .0
                {
                    let [a, b, c] = tri.map(|i| i as usize);
                    for (a, b) in [(a, b), (b, c), (c, a)] {
                        let rest = rig.skin[a].bind.distance(rig.skin[b].bind);
                        let length = points[a].distance(points[b]);
                        assert!(
                            length < (2. * rest).max(0.015),
                            "{:?} skirt stretched at turn {:.3}, {rest} to {length}",
                            rig.outfit,
                            preview.turn
                        );
                    }
                }
                if (0.7..0.84).contains(&preview.turn) {
                    let soles = BOOTS.map(|id| {
                        points[rig.parts[id].vertices.clone()]
                            .iter()
                            .map(|p| p.y)
                            .fold(f32::MAX, f32::min)
                    });
                    lifted |= soles[1] - soles[0] > 0.03;
                }
            }
            assert!(lifted, "{:?} lost the finishing kick", target.outfit);
        }
        Ok(())
    }

    #[test]
    fn fitting_room_blinks_turns_once_and_leaves_the_desktop_pose_alone() -> anyhow::Result<()> {
        let base = Rig::load()?;
        let santa = Rig::for_outfit(Outfit::Santa)?;
        let view = desktop::view(1800, 1200, 2., 2.);
        let mut desktop = Pet::new(&base, 37, view.limits());
        desktop.brain.x = 1.;
        desktop.brain.enter(Action::Rest);
        desktop.pose(&base);
        let position = desktop.drawing.bounds();
        let layout = Layout::new(&view, 2., view.screen((position.0 + position.1) * 0.5));
        let mut preview = Preview::new(&base, &desktop);
        let mut blink = false;
        let mut moved = false;
        let mut previous = None;
        for _ in 0..52 {
            assert!(preview.advance(DT, &base, &desktop, 1., None));
            let pose = &preview.pet.drawing;
            blink |= pose.blink[0] > 0.85;
            moved |= previous.is_some_and(|p| p != pose.bounds());
            previous = Some(pose.bounds());
        }
        assert!(moved && blink);
        let mut angle = preview.pet.brain.yaw;
        let mut total = 0.;
        preview.start_turn();
        let mut celebrated = false;
        let mut revealed = false;
        for _ in 0..90 {
            let rig = if revealed { &santa } else { &base };
            preview.advance(1. / 60., rig, &desktop, 1., None);
            if !revealed && preview.ready_to_dress() {
                assert!(preview.pet.brain.yaw.cos() < -0.9);
                desktop.change_outfit(&santa);
                preview.pet.change_outfit(&santa);
                revealed = true;
            }
            let d = &preview.pet.drawing;
            celebrated |= revealed
                && d.face[0] == 1.
                && !d.sprites.is_empty()
                && preview.pet.brain.yaw.cos() > 0.97;
            let yaw = preview.pet.brain.yaw;
            let delta = wrap(yaw - angle);
            assert!(delta.abs() < 0.55);
            total += delta;
            angle = yaw;
            let pose = preview.pet.drawing.bounds();
            let camera = layout.pet_view(&view, position, pose, 2., 1.);
            for edge in [pose.0, pose.1] {
                let point = layout.local(camera.screen(edge));
                assert!(
                    point.cmpge(STAGE).all() && point.cmple(STAGE + STAGE_SIZE).all(),
                    "out of preview at {yaw}: {point}"
                );
            }
        }
        assert!((total - TAU).abs() < 0.25, "rotation was {total}");
        assert!(celebrated);
        assert!(preview.pet.drawing.sprites.is_empty());
        assert_eq!(preview.turn, 1.);
        assert_eq!(desktop.brain.act, Action::Rest);
        assert_eq!(desktop.brain.x, 1.);
        assert_eq!(desktop.frame, 0);
        Ok(())
    }
}
