use super::{Game, Habits};
use crate::{
    brain::{Action::*, Intent},
    new_year::{NewYear, Sounds},
    pet::Pet,
    render::View,
    rig::{Outfit, Rig},
    touch::TouchInput,
};
use glam::Vec2;
use std::{f32::consts::TAU, ops::Range};
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceId, Touch, TouchPhase},
};

const SEED: u64 = 987654321;
const FRAME: f32 = 1. / 60.;
const DOWN: Vec2 = Vec2::new(-0.18, 1.02);

fn member(rig: &Rig, habits_seed: u64, solo: bool) -> Pet {
    let mut pet = Pet::new(rig, SEED, Vec2::new(9., 6.));
    let mut habits = Habits::new(habits_seed);
    habits.set_solo(solo, 0.);
    pet.brain.habits = Some(Box::new(habits));
    pet
}

fn habits(pet: &Pet) -> &Habits {
    pet.brain.habits.as_deref().unwrap()
}

fn set_solo(pet: &mut Pet, solo: bool, time: f32) {
    pet.brain.habits.as_mut().unwrap().set_solo(solo, time);
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}"
    );
}

fn advance(pet: &mut Pet, rig: &Rig, time: f32) {
    pet.advance(rig, FRAME, time);
    pet.stick();
}

fn advance_frames(pet: &mut Pet, rig: &Rig, frames: Range<usize>) {
    for i in frames {
        advance(pet, rig, i as f32 * FRAME);
    }
}

fn press_at_down(pet: &mut Pet, rig: &Rig, time: f32) {
    pet.moved(rig, DOWN, time);
    pet.button(rig, true, time);
}

fn pat_waypoint(pet: &Pet, elapsed: f32) -> Vec2 {
    let x = pet.brain.x + 0.2 * (elapsed * 1.2 * TAU).sin();
    Vec2::new(x, pet.drawing.bounds().1.y - 0.30)
}

pub(super) fn swing_waypoint(elapsed: f32, caught: Option<f32>) -> Option<Vec2> {
    let sway = match caught {
        Some(at) if elapsed - at >= 3. => return None,
        Some(at) => 0.4 * ((elapsed - at) * 0.75 * TAU).sin(),
        None if elapsed < 1.3 => 0.3 * (elapsed * 2.5 * TAU).sin(),
        None => 0.,
    };
    Some(Vec2::new(1.5 + sway, 1.45))
}

pub(super) fn play_input<'a>(
    rig: &'a Rig,
    game: Game,
    finish_swing: impl Fn(&mut Pet, f32) + 'a,
) -> impl FnMut(&mut Pet, usize) + 'a {
    let mut caught = None;
    move |p, i| {
        if i < 12 {
            return;
        }
        let t = i as f32 / 60.;
        let u = t - 0.2;
        match game {
            Game::Pat if u < 1.35 => {
                p.moved(rig, pat_waypoint(p, u), t);
            }
            Game::Poke | Game::Lift if i == 12 => press_at_down(p, rig, t),
            Game::Poke if i == 15 => p.button(rig, false, t),
            Game::Lift if i <= 42 => {
                p.moved(rig, DOWN + Vec2::new(0.12, 0.65) * (u * 2.).min(1.), t);
            }
            Game::Lift if i == 54 => p.button(rig, false, t),
            Game::Swing => {
                if p.brain.act == Hang {
                    caught.get_or_insert(u);
                }
                if let Some(q) = swing_waypoint(u, caught) {
                    p.moved(rig, q, t);
                } else if p.brain.act == Hang {
                    finish_swing(p, t);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn release_swing(p: &mut Pet, rig: &Rig, t: f32) {
    p.button(rig, true, t);
    p.button(rig, false, t);
    p.moved(rig, Vec2::new(1.5, 0.25), t);
}

#[test]
fn each_real_play_learns_once_and_selects_after_its_animation() {
    let rig = Rig::load().unwrap();
    for (game, reaction, learned, seed) in [
        (Game::Pat, Delight, -0.2, SEED + 1),
        (Game::Swing, Land, 0.2, SEED),
        (Game::Lift, Land, 0.2, SEED + 1),
        (Game::Poke, Poke, -0.2, SEED),
    ] {
        let mut expected = Habits::new(seed);
        expected.finish(game);
        let target = expected.choose(true).unwrap();

        let mut pet = member(&rig, seed, true);
        let mut input = play_input(&rig, game, |p, t| release_swing(p, &rig, t));
        let mut seen = Vec::new();
        let mut selected = false;
        let mut reached = false;
        for i in 0..1200 {
            input(&mut pet, i);
            let before = pet.brain.act;
            let rng = habits(&pet).rng;
            advance(&mut pet, &rig, i as f32 / 60.);
            let act = pet.brain.act;
            if seen.last() != Some(&act) {
                seen.push(act);
            }
            if habits(&pet).rng != rng {
                assert!(!selected, "{game:?} chose twice");
                selected = true;
                assert_eq!(before, reaction, "{game:?} {seen:?}");
                assert_eq!(habits(&pet).rng, expected.rng);
                near(habits(&pet).memory, learned);
                assert!(habits(&pet).pending.is_none(), "{game:?}");
            }
            if selected && !reached {
                assert!(matches!(
                    (target, act),
                    (Stand, Stand | Rise) | (Watch, Watch | Sit)
                ));
                reached = act == target;
            }
        }
        assert!(
            reached,
            "{game:?} expected {target:?} after {reaction:?}: {seen:?}"
        );
        near(habits(&pet).memory, learned);
    }
}

#[test]
fn touch_end_learns_once_and_touch_cancel_does_not_erase_it() {
    use TouchPhase::*;
    let rig = Rig::load().unwrap();
    let view = View::new(1024, 704, 1.);
    let mut pet = member(&rig, SEED, true);
    let mut touch = TouchInput::default();
    let point = view.screen(DOWN);
    for (id, phase, time) in [
        (1, Started, 0.),
        (1, Ended, 0.09),
        (1, Ended, 0.1),
        (2, Started, 0.11),
        (2, Cancelled, 0.15),
    ] {
        let event = Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(point.x.into(), point.y.into()),
            force: None,
            id,
        };
        touch.event(event, time, &view, 1., &rig, &mut pet);
    }
    near(habits(&pet).memory, 0.);
    advance_frames(&mut pet, &rig, 10..120);
    near(habits(&pet).memory, -0.2);
}

#[test]
fn a_released_poke_survives_cursor_exit_while_the_stage_is_visible() {
    let rig = Rig::load().unwrap();
    for (hidden, expected) in [(false, -0.2), (true, 0.)] {
        let mut pet = member(&rig, SEED, true);
        press_at_down(&mut pet, &rig, 0.);
        pet.button(&rig, false, 0.1);
        assert_eq!(pet.brain.act, Poke);
        near(habits(&pet).memory, 0.);

        if hidden {
            pet.brain.habits.as_mut().unwrap().set_occluded(true, 0.1);
        }
        pet.cancel();
        assert!(pet.brain.pointer.is_none());
        if hidden {
            let before = pet.brain.serial;
            press_at_down(&mut pet, &rig, 0.103);
            pet.button(&rig, false, 0.107);
            assert_eq!(pet.brain.act, Poke);
            assert_eq!(pet.brain.serial, before + 1);
            assert!(habits(&pet).input.is_none());
            pet.brain.habits.as_mut().unwrap().set_occluded(false, 0.11);
        }
        advance_frames(&mut pet, &rig, 7..90);
        near(habits(&pet).memory, expected);
    }
}

#[test]
fn forced_animations_do_not_count_as_input() {
    let rig = Rig::load().unwrap();
    let mut pet = member(&rig, SEED, true);
    pet.brain.enter(Poke);
    advance_frames(&mut pet, &rig, 0..60);
    pet.brain.respond(Intent::Pat);
    assert_eq!(pet.brain.act, Pat);
    advance_frames(&mut pet, &rig, 60..180);
    near(habits(&pet).memory, 0.);
    assert!(habits(&pet).pending.is_none());
}

#[test]
fn changing_outfits_preserves_memory_and_the_next_poke_counts_once() {
    let rig = Rig::load().unwrap();
    let sheep = Rig::for_outfit(Outfit::Sheep).unwrap();
    let mut pet = member(&rig, SEED, true);
    press_at_down(&mut pet, &rig, 0.);
    pet.button(&rig, false, 0.1);
    advance_frames(&mut pet, &rig, 7..120);
    near(habits(&pet).memory, -0.2);

    pet.cancel();
    let rng = habits(&pet).rng;
    assert!(pet.can_change_outfit());
    pet.change_outfit(&sheep);
    near(habits(&pet).memory, -0.2);
    assert_eq!(habits(&pet).rng, rng);

    press_at_down(&mut pet, &sheep, 2.);
    pet.button(&sheep, false, 2.1);
    assert_eq!(pet.brain.act, Poke);
    advance_frames(&mut pet, &sheep, 127..240);
    near(habits(&pet).memory, -0.36);
}

#[test]
fn countdown_blocks_greetings_and_midnight_delight_is_not_play() {
    let rig = Rig::load().unwrap();
    let mut pet = member(&rig, SEED, true);
    let mut event = NewYear::default();
    let mut sounds = Sounds::default();
    let rng = habits(&pet).rng;
    advance_frames(&mut pet, &rig, 0..42);
    assert!(pet.brain.can_greet());

    event.advance(Some(-500), &mut pet, &mut sounds);
    pet.brain.greet(1.);
    assert_eq!(pet.brain.countdown, Some(-500));
    assert!(!pet.brain.is_greeting());
    event.advance(Some(0), &mut pet, &mut sounds);
    assert_eq!(pet.brain.act, Delight);
    event.advance(None, &mut pet, &mut sounds);
    advance_frames(&mut pet, &rig, 42..150);
    assert!(pet.brain.can_greet());
    near(habits(&pet).memory, 0.);
    assert_eq!(habits(&pet).rng, rng);
}

#[test]
fn a_lift_needs_height_and_a_normal_release() {
    #[derive(Debug)]
    enum Release {
        Normal,
        Cancelled,
        Thrown,
    }
    use Release::*;

    let rig = Rig::load().unwrap();
    for (height, release, expected) in [
        (0., Normal, 0.),
        (0.1, Normal, 0.),
        (0.72, Cancelled, 0.),
        (0.72, Thrown, 0.),
        (0.72, Normal, 0.2),
    ] {
        let mut pet = member(&rig, SEED, true);
        press_at_down(&mut pet, &rig, 0.);
        let shift = 0.8 * Vec2::Y;
        pet.relocate(shift);
        let target = DOWN + shift + Vec2::new(0.38, height);
        pet.moved(&rig, target, 0.3);
        assert_eq!(pet.brain.act, Hold, "{height} {release:?}");
        match release {
            Cancelled => pet.cancel(),
            Thrown => {
                pet.moved(&rig, target + 0.9 * Vec2::X, 0.33);
                pet.button(&rig, false, 0.33);
            }
            Normal => {
                pet.button(&rig, false, 0.6);
                pet.cancel();
            }
        }
        assert_eq!(pet.brain.act, Drop);
        near(habits(&pet).memory, 0.);
        advance_frames(&mut pet, &rig, 37..300);
        near(habits(&pet).memory, expected);
    }
}

#[test]
fn a_lift_during_a_hop_requires_raising_the_pointer() {
    let rig = Rig::load().unwrap();
    let drags = [
        (0, 0., false),
        (18, 0., false),
        (18, 0.1, false),
        (18, 0.35, false),
        (0, 0.35, true),
    ];
    let memories = drags.map(|(delay, rise, at_ceiling)| {
        let mut pet = member(&rig, SEED, true);
        pet.brain.enter(Hop);
        advance_frames(&mut pet, &rig, 1..36);
        let (lo, hi) = pet.drawing.bounds();
        assert!(lo.y > 0.2);
        let start = Vec2::new(pet.brain.x - 0.16, lo.y + 0.314);
        let down_t = 36. * FRAME;
        pet.moved(&rig, start, down_t);
        pet.button(&rig, true, down_t);

        let drag = 36 + delay;
        advance_frames(&mut pet, &rig, 36..drag);
        assert_eq!(pet.brain.act, Hop);
        if at_ceiling {
            pet.brain.limits.y = hi.y + crate::brain::SCREEN_MARGIN + 0.05;
        }
        let target = start + Vec2::new(0.38, rise);
        pet.moved(&rig, target, drag as f32 * FRAME + 0.006);
        assert_eq!(pet.brain.act, Hold);
        if at_ceiling {
            pet.stick();
            near(pet.drawing.bounds().0.y - lo.y, 0.05);
        }

        let release = drag + 19;
        advance_frames(&mut pet, &rig, drag + 1..release);
        pet.button(&rig, false, release as f32 * FRAME);
        assert_eq!(pet.brain.act, Drop);
        let mut landed = false;
        for frame in release..180 {
            advance(&mut pet, &rig, frame as f32 * FRAME);
            landed |= pet.brain.act == Land;
        }
        assert!(landed);
        habits(&pet).memory
    });
    assert_eq!(memories, [0., 0., 0., 0.2, 0.]);
}

#[test]
fn a_cancelled_or_unattributed_swing_does_not_change_memory() {
    #[derive(Clone, Copy, Debug)]
    enum Interruption {
        CancelledGrip,
        AnotherPetJoined,
        AnotherPetLeft,
    }
    use Interruption::*;

    let rig = Rig::load().unwrap();
    for interruption in [CancelledGrip, AnotherPetJoined, AnotherPetLeft] {
        let solo = !matches!(interruption, AnotherPetLeft);
        let mut pet = member(&rig, SEED, solo);
        let mut input = play_input(&rig, Game::Swing, |p, t| match interruption {
            CancelledGrip => p.cancel(),
            AnotherPetJoined | AnotherPetLeft => release_swing(p, &rig, t),
        });
        let mut joined = None;
        let mut landed = false;
        for i in 0..600 {
            let time = i as f32 / 60.;
            match (interruption, joined) {
                (AnotherPetLeft, _) if i == 25 => {
                    assert!(!pet.brain.chase_active);
                    set_solo(&mut pet, true, time);
                }
                (AnotherPetJoined, None) if pet.brain.act == Hang => {
                    set_solo(&mut pet, false, time);
                    joined = Some(i);
                }
                (AnotherPetJoined, Some(frame)) if i == frame + 1 => set_solo(&mut pet, true, time),
                _ => {}
            }
            input(&mut pet, i);
            advance(&mut pet, &rig, time);
            landed |= pet.brain.act == Land;
        }
        assert!(landed, "{interruption:?}");
        assert_eq!(joined.is_some(), matches!(interruption, AnotherPetJoined));
        near(habits(&pet).memory, 0.);
    }
}

#[test]
fn two_pets_learn_independently_and_replacement_starts_empty() {
    let rig = Rig::load().unwrap();
    let [mut a, mut b] = [SEED, SEED + 1].map(|seed| member(&rig, seed, false));
    let mut lift = play_input(&rig, Game::Lift, |_, _| {});
    let mut poke = play_input(&rig, Game::Poke, |_, _| {});

    for i in 0..240 {
        lift(&mut a, i);
        poke(&mut b, i);
        let time = i as f32 / 60.;
        advance(&mut a, &rig, time);
        advance(&mut b, &rig, time);
    }
    near(habits(&a).memory, 0.2);
    near(habits(&b).memory, -0.2);

    let original_bias = habits(&a).bias;
    drop(b);
    let replacement = member(&rig, SEED + 1, true);
    near(habits(&replacement).memory, 0.);
    a.cancel();
    advance_frames(&mut a, &rig, 240..900);
    near(habits(&a).memory, 0.2);
    near(habits(&a).bias, original_bias);
    near(habits(&member(&rig, SEED, true)).memory, 0.);
}

#[test]
fn only_attributed_completed_strokes_change_memory() {
    let rig = Rig::load().unwrap();
    let mut pets = [0, 1].map(|seed| member(&rig, seed, false));
    let mut delighted = [false; 2];
    for i in 0..240 {
        let time = i as f32 / 60.;
        let elapsed = time - 0.2;
        if i == 20 {
            assert_ne!(pets[0].brain.act, Pat);
            set_solo(&mut pets[0], true, time);
        }
        let point = (0. ..1.35)
            .contains(&elapsed)
            .then(|| pat_waypoint(&pets[0], elapsed));
        for (pet, reacted) in pets.iter_mut().zip(&mut delighted) {
            if let Some(point) = point {
                pet.moved(&rig, point, time);
            }
            advance(pet, &rig, time);
            *reacted |= pet.brain.act == Delight;
        }
    }
    assert_eq!(delighted, [true; 2]);
    for pet in &pets {
        near(habits(pet).memory, 0.);
    }

    for lift in [false, true] {
        let mut pet = member(&rig, 0, false);
        pet.brain.enter(Hop);
        press_at_down(&mut pet, &rig, 0.);
        // Include the first half of the stroke so motion spans 0.1 to 0.6 s.
        pet.moved(&rig, DOWN + 0.04 * Vec2::X, 0.1);
        pet.moved(&rig, DOWN + 0.08 * Vec2::X, 0.2);
        pet.moved(&rig, DOWN, 0.31);
        assert_eq!(pet.brain.act, Pat);
        if lift {
            pet.moved(&rig, DOWN + 0.8 * Vec2::Y, 0.6);
            assert_eq!(pet.brain.act, Hold);
        } else {
            pet.moved(&rig, DOWN + 0.06 * Vec2::X, 0.45);
            pet.moved(&rig, DOWN, 0.6);
        }
        advance_frames(&mut pet, &rig, 36..78);
        assert_eq!(pet.brain.act, if lift { Hold } else { Delight });
        near(habits(&pet).memory, 0.);
        pet.button(&rig, false, 1.3);
        advance_frames(&mut pet, &rig, 78..180);
        near(habits(&pet).memory, if lift { 0. } else { -0.2 });
    }
}

#[test]
fn the_same_play_keeps_small_differences_between_pets() {
    let [mut a, mut b] = [0, 1].map(Habits::new);
    near(a.bias, 0.08);
    near(b.bias, -0.08);
    for h in [&mut a, &mut b] {
        h.finish(Game::Pat);
        near(h.memory, -0.2);
        near(h.pending.unwrap(), 0.5 - h.bias);
    }
    near((a.pending.unwrap() - b.pending.unwrap()).abs(), 0.16);
}

#[test]
fn more_recent_play_has_more_weight_and_an_idle_choice_expires() {
    let probabilities = [
        ([Game::Lift, Game::Poke], -0.04),
        ([Game::Poke, Game::Lift], 0.04),
    ]
    .map(|(games, memory)| {
        let mut h = Habits::new(SEED);
        for game in games {
            h.finish(game);
            assert!(h.choose(true).is_some());
            assert!(h.choose(true).is_none());
        }
        near(h.memory, memory);

        h.finish(Game::Poke);
        let probability = h.pending.unwrap();
        near(probability, 0.5 + 0.25 * memory - h.bias);
        assert!(h.choose(false).is_none());
        assert!(h.choose(true).is_none());
        near(h.memory, 0.8 * memory - 0.2);
        probability
    });
    near(probabilities[1] - probabilities[0], 0.02);
}

#[test]
fn a_poke_uses_the_memory_from_the_start_of_its_contact() {
    let mut h = Habits::new(SEED);
    h.press();
    h.poke();
    h.release_contact();

    h.press();
    h.transition(Poke, Rest);
    near(h.memory, -0.2);
    assert!(h.choose(true).is_none());

    h.poke();
    h.release_contact();
    h.transition(Poke, Rest);
    near(h.pending.unwrap(), 0.5 - h.bias);
    near(h.memory, -0.36);
}

fn lift_after_press(rig: &Rig, poke: bool, dip: bool, hz: usize, solo: bool) -> f32 {
    let mut pet = member(rig, SEED, solo);
    let mut start = None;
    let mut cleared = false;
    let mut landed = false;
    for i in 0..3 * hz {
        let t = i as f32 / hz as f32;
        // Keep the same press and release times at all three input rates.
        let sample = i * 120 / hz;
        match sample {
            24 if poke => press_at_down(&mut pet, rig, t),
            32 if poke => {
                pet.button(rig, false, t);
                assert_eq!(pet.brain.act, Poke);
            }
            44 => press_at_down(&mut pet, rig, t),
            48 if dip => {
                pet.moved(rig, DOWN - Vec2::Y * 0.09, t);
                assert_eq!(pet.brain.act, Press);
            }
            60..=104 => {
                let rise = (sample - 56) as f32 / 48.;
                let q = DOWN + Vec2::new(0.15, 0.69) * rise;
                let y = pet.drawing.bounds().0.y;
                pet.moved(rig, q, t);
                if pet.brain.act == Hold {
                    let before = *start.get_or_insert(y);
                    cleared |= pet.brain.y > before + 0.20 && q.y > DOWN.y + 0.20;
                }
            }
            160 => {
                pet.button(rig, false, t);
                assert_eq!(pet.brain.act, Drop);
            }
            _ => {}
        }
        pet.advance(rig, 1. / hz as f32, t);
        pet.stick();
        landed |= pet.brain.act == Land;
    }
    assert!(cleared && landed);
    habits(&pet).memory
}

#[test]
fn a_press_interrupting_a_poke_can_still_become_a_lift() {
    let rig = Rig::load().unwrap();
    for hz in [30, 60, 120] {
        for solo in [true, false] {
            near(lift_after_press(&rig, true, false, hz, solo), 0.2);
            near(lift_after_press(&rig, false, true, hz, solo), 0.2);
            near(lift_after_press(&rig, true, true, hz, solo), 0.2);
        }
    }
}

fn tail_point(p: &Pet, rig: &Rig) -> Vec2 {
    let (lo, hi) = p.drawing.bounds();
    for i in 0..44 {
        for j in 0..36 {
            let q = lo + (hi - lo) * Vec2::new((i as f32 + 0.5) / 44., (j as f32 + 0.5) / 36.);
            if p.drawing
                .pick(rig, q)
                .is_some_and(|h| crate::rig::TAILS.contains(&h.part))
            {
                return q;
            }
        }
    }
    panic!("No visible tail found")
}

#[test]
fn a_light_tug_cannot_finish_an_interrupted_poke_or_landing() {
    let rig = Rig::load().unwrap();
    for game in [Game::Poke, Game::Lift, Game::Swing] {
        for tug in [false, true] {
            let mut pet = member(&rig, SEED, true);
            let mut input = play_input(&rig, game, |p, t| release_swing(p, &rig, t));
            let mut frame = 0;
            while frame < 600 {
                input(&mut pet, frame);
                if matches!(pet.brain.act, Poke | Land) {
                    break;
                }
                advance(&mut pet, &rig, frame as f32 * FRAME);
                frame += 1;
            }
            advance_frames(&mut pet, &rig, frame..frame + 12);
            assert!(matches!(pet.brain.act, Poke | Land));
            near(pet.brain.t, 0.20);

            // Same grip, destination and release. Only the small first motion differs.
            let q = tail_point(&pet, &rig);
            let delta = Vec2::new(0.49, 0.92);
            let start = frame + 12;
            pet.moved(&rig, q, start as f32 * FRAME);
            pet.button(&rig, true, start as f32 * FRAME);
            advance(&mut pet, &rig, start as f32 * FRAME);
            if tug {
                pet.moved(&rig, q + delta * 0.027, (start + 1) as f32 * FRAME);
                assert!(pet.brain.tail_grip.is_some());
            }
            advance_frames(&mut pet, &rig, start + 1..start + 4);
            near(habits(&pet).memory, 0.);
            let y = pet.drawing.bounds().0.y;
            pet.moved(&rig, q + delta, (start + 4) as f32 * FRAME);
            assert_eq!(pet.brain.act, Hold);
            assert!(pet.brain.y > y + 0.20);
            advance_frames(&mut pet, &rig, start + 4..start + 25);
            pet.button(&rig, false, (start + 25) as f32 * FRAME);
            assert_eq!(pet.brain.act, Drop);
            advance_frames(&mut pet, &rig, start + 25..start + 150);
            near(habits(&pet).memory, 0.2);
        }
    }
}

#[test]
fn short_strokes_still_delight_without_learning_or_choosing_a_pose() {
    let rig = Rig::load().unwrap();
    for (held, solo) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut pet = member(&rig, SEED, solo);
        let rng = habits(&pet).rng;
        let mut delighted = false;
        for i in 0..180 {
            let t = i as f32 * FRAME;
            if held {
                match i {
                    12 => press_at_down(&mut pet, &rig, t),
                    15 => {
                        pet.moved(&rig, DOWN + Vec2::X * 0.08, t);
                    }
                    19 => {
                        pet.moved(&rig, DOWN, t);
                    }
                    20 => pet.button(&rig, false, t),
                    _ => {}
                }
            } else if (12..=22).contains(&i) {
                let q = pat_waypoint(&pet, t - 0.2);
                pet.moved(&rig, q, t);
            }
            advance(&mut pet, &rig, t);
            delighted |= pet.brain.act == Delight;
        }
        assert!(delighted);
        near(habits(&pet).memory, 0.);
        assert_eq!(habits(&pet).rng, rng);
    }
}

#[test]
fn only_continuous_motion_counts_toward_the_pat_threshold() {
    let rig = Rig::load().unwrap();
    for (ages, expected) in [
        ([0., 0.10, 0.22, 0.33, 0.449], 0.),
        ([0., 0.10, 0.22, 0.33, 0.450], -0.2),
        ([0., 0.10, 0.22, 0.42, 0.54], 0.),
    ] {
        let mut pet = member(&rig, SEED, false);
        press_at_down(&mut pet, &rig, 0.);
        let mut last = 0.;
        for (i, age) in ages.into_iter().enumerate() {
            let t = 0.05 + age;
            pet.advance(&rig, t - last, t);
            let dx = if i % 2 == 0 { 0.08 } else { 0. };
            pet.moved(&rig, DOWN + Vec2::X * dx, t);
            last = t;
        }
        assert_eq!(pet.brain.act, Pat);
        // The button is still down when the reaction ends.
        for i in 1..=45 {
            advance(&mut pet, &rig, last + i as f32 * FRAME);
        }
        assert_eq!(pet.brain.act, Delight);
        near(habits(&pet).memory, 0.);
        pet.button(&rig, false, last + 0.75);
        for i in 46..=165 {
            advance(&mut pet, &rig, last + i as f32 * FRAME);
        }
        near(habits(&pet).memory, expected);
    }
}

#[test]
fn a_long_touch_stroke_needs_a_normal_release() {
    use TouchPhase::*;
    let rig = Rig::load().unwrap();
    let view = View::new(1024, 704, 1.);
    for (end, expected) in [(Ended, -0.2), (Cancelled, 0.)] {
        let mut pet = member(&rig, SEED, false);
        let mut touch = TouchInput::default();
        for i in 0..180 {
            let t = i as f32 * FRAME;
            if i <= 40 {
                let dx = 0.12 * (t * 1.8 * TAU).sin();
                let point = view.screen(DOWN + Vec2::X * dx);
                let event = Touch {
                    device_id: DeviceId::dummy(),
                    phase: match i {
                        0 => Started,
                        40 => end,
                        _ => Moved,
                    },
                    location: PhysicalPosition::new(point.x.into(), point.y.into()),
                    force: None,
                    id: 1,
                };
                touch.event(event, t, &view, 1., &rig, &mut pet);
                if i == 39 {
                    assert_eq!(pet.brain.act, Pat);
                }
            }
            advance(&mut pet, &rig, t);
        }
        near(habits(&pet).memory, expected);
    }
}
