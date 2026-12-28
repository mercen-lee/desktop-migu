use super::*;
use crate::{
    brain::{Brain, Intent},
    gesture::Gesture,
    pet::Pet,
    rig::{FACE, Hit, Rig},
};
use glam::{Vec2, Vec3};
use std::f32::consts::TAU;

const GAMES: [Game; 4] = [Game::Pat, Game::Swing, Game::Lift, Game::Poke];

fn habits(b: &mut Brain) -> &mut Habits {
    b.habits.as_deref_mut().unwrap()
}

#[test]
fn each_first_gesture_finishes_its_animation_before_the_choice() {
    let rig = Rig::load().unwrap();
    for game in GAMES {
        let mut session = Session::default();
        let mut p = Pet::new(&rig, 987654321, Vec2::new(9., 6.));
        p.brain.habits = Some(session.join());
        let start = Instant::now();
        let down = Vec2::new(-0.18, 1.02);
        let goal = Vec2::new(1.5, 1.45);
        let mut caught = None;
        let mut seen = Vec::new();
        let mut arrived = false;
        for i in 0..1200 {
            let t = i as f32 / 60.;
            let u = t - 0.2;
            habits(&mut p.brain).clock = Some(start + Duration::from_secs_f32(t));
            if i >= 12 {
                match game {
                    Game::Pat if u < 1.35 => {
                        let x = p.brain.x + 0.2 * (u * 1.2 * TAU).sin();
                        p.moved(&rig, Vec2::new(x, p.drawing.bounds().1.y - 0.30), t);
                    }
                    Game::Poke | Game::Lift if i == 12 => {
                        p.moved(&rig, down, t);
                        p.button(&rig, true, t);
                    }
                    Game::Poke if i == 15 => p.button(&rig, false, t),
                    Game::Lift if i <= 42 => {
                        p.moved(&rig, down + Vec2::new(0.12, 0.65) * (u * 2.).min(1.), t);
                    }
                    Game::Lift if i == 54 => p.button(&rig, false, t),
                    Game::Swing => {
                        if p.brain.act == Hang {
                            caught.get_or_insert(u);
                        }
                        let sway = match caught {
                            Some(at) if u - at >= 3. => {
                                if p.brain.act == Hang {
                                    p.button(&rig, true, t);
                                    p.button(&rig, false, t);
                                    p.moved(&rig, Vec2::new(goal.x, 0.25), t);
                                }
                                0.
                            }
                            Some(at) => 0.4 * ((u - at) * 0.75 * TAU).sin(),
                            None if u < 1.3 => 0.3 * (u * 2.5 * TAU).sin(),
                            None => 0.,
                        };
                        if caught.is_none_or(|at| u - at < 3.) {
                            p.moved(&rig, goal + Vec2::X * sway, t);
                        }
                    }
                    _ => {}
                }
            }
            p.advance(&rig, 1. / 60., t);
            p.stick();
            p.presented();
            if seen.last() != Some(&p.brain.act) {
                seen.push(p.brain.act);
            }
            if let Turn::Watching(sample) = session.cursor.borrow().turn {
                assert_eq!(sample.game, game);
                let expected = match game {
                    Game::Pat => Delight,
                    Game::Swing | Game::Lift => Land,
                    Game::Poke => Poke,
                };
                assert!(seen.contains(&expected));
                arrived |= sample.action == p.brain.act;
            }
            if habits(&mut p.brain).model.outcomes() == (0, 1) {
                break;
            }
        }
        assert!(arrived, "{game:?} {seen:?}");
        assert_eq!(habits(&mut p.brain).model.outcomes(), (0, 1));
    }
}

fn member(session: &mut Session) -> Brain {
    member_with_seed(session, 12345)
}

fn member_with_seed(session: &mut Session, seed: u64) -> Brain {
    let mut b = Brain::new(seed, Vec2::new(9., 6.));
    b.habits = Some(session.join());
    let h = habits(&mut b);
    h.clock = Some(Instant::now());
    h.presented(0, Rest);
    b
}

fn frames(b: &mut Brain, n: usize) {
    for _ in 0..n {
        let h = habits(b);
        h.clock = Some(h.now() + Duration::from_millis(50));
        b.tick();
        let (serial, act) = (b.serial, b.act);
        habits(b).presented(serial, act);
    }
}

fn press(b: &mut Brain) -> Gesture {
    let mut g = Gesture::default();
    let hit = Hit {
        part: FACE,
        pos: Vec3::new(b.x, 1., 0.),
        tri: 0,
        bary: Vec3::X,
    };
    g.press(0., b, Some(hit), 0.05);
    g
}

fn tap(b: &mut Brain) {
    press(b).release(0.05, b);
}

fn swing(b: &mut Brain) {
    b.enter(Tiptoe);
    b.enter(Hang);
    for sway in [0.2, -0.2, 0.2, -0.2] {
        b.sway = sway;
        frames(b, 1);
    }
    b.respond(Intent::Release(Vec2::ZERO));
}

#[test]
fn a_late_release_counts_once_and_cannot_start_a_chain() {
    let mut s = Session::default();
    let mut b = member(&mut s);
    tap(&mut b);
    frames(&mut b, 10 + 159);
    assert!(matches!(s.cursor.borrow().turn, Turn::Watching(_)));
    let mut finger = press(&mut b);
    frames(&mut b, 6);
    finger.release(0.3, &mut b);
    frames(&mut b, 12);
    assert_eq!(habits(&mut b).model.outcomes(), (1, 1));
    assert!(matches!(s.cursor.borrow().turn, Turn::Free));
    b.respond(Intent::Pat);
    frames(&mut b, 45);
    tap(&mut b);
    frames(&mut b, 12);
    assert_eq!(habits(&mut b).model.outcomes(), (2, 2));
    b.respond(Intent::Pat);
    frames(&mut b, 220);
    assert_eq!(habits(&mut b).model.outcomes(), (2, 2));
}

#[test]
fn input_after_the_deadline_preserves_the_previous_pets_observation() {
    for same in [true, false] {
        for late in [Duration::ZERO, Duration::from_millis(1)] {
            let mut s = Session::default();
            let mut a = member(&mut s);
            let mut b = member(&mut s);
            tap(&mut a);
            frames(&mut a, 10 + 159);
            let deadline = s.cursor.borrow().guard.unwrap();
            assert!(matches!(s.cursor.borrow().turn, Turn::Watching(_)));
            let now = deadline + late;
            habits(&mut a).clock = Some(now);
            habits(&mut b).clock = Some(now);
            habits(&mut b).presented(0, Rest);
            tap(if same { &mut a } else { &mut b });
            for _ in 0..12 {
                frames(&mut a, 1);
                frames(&mut b, 1);
            }
            assert_eq!(habits(&mut a).model.outcomes(), (0, 1));
            assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
            assert!(matches!(s.cursor.borrow().turn, Turn::Watching(_)));
            let next = if same { &mut a } else { &mut b };
            frames(next, 160);
            assert_eq!(habits(next).model.outcomes(), (0, if same { 2 } else { 1 }));
        }
    }
}

#[test]
fn another_window_cannot_confirm_a_stale_observation() {
    let mut s = Session::default();
    let [mut a, mut b] = [(); 2].map(|_| member(&mut s));
    tap(&mut a);
    frames(&mut a, 10 + 159);
    let deadline = s.cursor.borrow().guard.unwrap();
    habits(&mut b).clock = Some(deadline);
    habits(&mut b).presented(0, Rest);
    tap(&mut b);
    habits(&mut a).clock = Some(deadline + FRAME_GAP);
    frames(&mut a, 1);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
    frames(&mut b, 180);
    assert_eq!(habits(&mut b).model.outcomes(), (0, 1));
}

#[test]
fn missing_or_stale_frames_cannot_start_a_lesson() {
    let mut s = Session::default();
    let mut b = member(&mut s);
    for submit in [false, true] {
        tap(&mut b);
        frames(&mut b, 9);
        b.tick();
        assert!(matches!(s.cursor.borrow().turn, Turn::PendingFrame { .. }));
        if submit {
            let stale = b.serial - 1;
            habits(&mut b).presented(stale, Rest);
        } else {
            tap(&mut b);
        }
        frames(&mut b, 200);
        assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
    }
}

#[test]
fn closing_the_owner_releases_the_pointer_and_its_guard() {
    let mut s = Session::default();
    let mut a = member(&mut s);
    tap(&mut a);
    frames(&mut a, 12);
    let _finger = press(&mut a);
    drop(a);
    let mut b = member(&mut s);
    tap(&mut b);
    frames(&mut b, 180);
    assert_eq!(habits(&mut b).model.outcomes(), (0, 1));
}

#[test]
fn switching_pets_or_losing_visibility_is_not_a_negative() {
    let mut s = Session::default();
    let mut a = member(&mut s);
    let mut b = member(&mut s);
    tap(&mut a);
    frames(&mut a, 12);
    frames(&mut b, 12);
    tap(&mut b);
    frames(&mut b, 210);
    frames(&mut a, 210);
    for pet in [&mut a, &mut b] {
        assert_eq!(habits(pet).model.outcomes(), (0, 0));
    }
    tap(&mut a);
    frames(&mut a, 12);
    habits(&mut a).hide();
    frames(&mut a, 190);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
    tap(&mut a);
    frames(&mut a, 12);
    let h = habits(&mut a);
    h.clock = Some(h.now() + FRAME_GAP);
    frames(&mut a, 190);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
}

#[test]
fn autonomous_screen_bump_preserves_a_visible_unanswered_observation() {
    let mut session = Session::default();
    // This seed starts an idle run toward the nearby screen edge before the deadline.
    let mut b = member_with_seed(&mut session, 14);
    b.x = 7.8;
    tap(&mut b);
    frames(&mut b, 10);
    let visible_since = habits(&mut b).now();
    let bumped = (0..159).any(|_| {
        let before = b.act;
        frames(&mut b, 1);
        matches!(before, Run | Skip) && b.act == Bump
    });
    assert!(bumped && habits(&mut b).now() < visible_since + FOLLOW);
    frames(&mut b, 160);
    assert_eq!(habits(&mut b).model.outcomes(), (0, 1));
}

#[test]
fn unconfirmed_contacts_and_cancellation_are_never_scored() {
    let mut s = Session::default();
    let mut a = member(&mut s);
    a.enter(Poke);
    frames(&mut a, 12);
    assert!(matches!(s.cursor.borrow().turn, Turn::Free));
    tap(&mut a);
    frames(&mut a, 14);
    a.enter(Poke);
    frames(&mut a, 180);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
    tap(&mut a);
    a.respond(Intent::Cancel);
    frames(&mut a, 12);
    assert!(matches!(s.cursor.borrow().turn, Turn::Skip));
}

#[test]
fn a_shared_summon_requires_exactly_one_catch() {
    for both in [false, true] {
        let mut s = Session::default();
        let [mut a, mut b] = [(); 2].map(|_| member(&mut s));
        for p in [&mut a, &mut b] {
            p.pointer_event(Vec2::Y, Vec2::ZERO);
            p.respond(Intent::Call);
        }
        if !both {
            b.enter(Bump);
        }
        for p in [&mut a, &mut b] {
            if p.chase_active {
                swing(p);
            }
        }
        for _ in 0..220 {
            frames(&mut a, 1);
            frames(&mut b, 1);
        }
        assert_eq!(s.cursor.borrow().active, 0);
        assert_eq!(habits(&mut a).model.outcomes(), (0, u32::from(!both)));
        assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
    }
}

fn completed_swing_with_another_pet_still_chasing() -> (Brain, Brain) {
    let mut session = Session::default();
    let [mut a, mut b] = [(); 2].map(|_| member(&mut session));
    b.x = -6.;
    habits(&mut a).clock = Some(habits(&mut b).now());
    habits(&mut a).presented(0, Rest);
    tap(&mut a);
    for p in [&mut a, &mut b] {
        frames(p, 10);
        p.pointer_event(Vec2::Y, Vec2::ZERO);
        p.respond(Intent::Call);
    }
    b.enter(Chase);
    swing(&mut a);
    frames(&mut a, 20);
    frames(&mut b, 24);
    assert_eq!(a.act, Rest);
    assert!(b.chase_active);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
    (a, b)
}

#[test]
fn a_new_tap_credits_the_single_swing_to_its_owner_once() {
    for same in [true, false] {
        let (mut a, mut b) = completed_swing_with_another_pet_still_chasing();
        b.lost_pointer();
        assert_eq!(b.act, Sit);
        // The new tap lands before A presents again.
        tap(if same { &mut a } else { &mut b });
        let immediate = if same { (1, 1) } else { (0, 0) };
        assert_eq!(habits(&mut a).model.outcomes(), immediate);
        assert_eq!(habits(&mut b).model.outcomes(), (0, 0));

        frames(&mut a, 20);
        frames(&mut b, 20);
        assert_eq!(habits(&mut a).model.outcomes(), (1, 1));
        assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
    }
}

#[test]
fn a_completed_swing_survives_a_new_press_cancelled_while_visible() {
    for hidden in [false, true] {
        let (mut a, mut b) = completed_swing_with_another_pet_still_chasing();
        b.lost_pointer();
        tap(&mut b);
        if hidden {
            habits(&mut a).hide();
        } else {
            press(&mut a).cancel(&mut a);
        }

        frames(&mut a, 20);
        frames(&mut b, 20);
        let credited = u32::from(!hidden);
        assert_eq!(habits(&mut a).model.outcomes(), (credited, credited));
        assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
    }
}

#[test]
fn a_late_second_catch_invalidates_the_completed_swing() {
    let (mut a, mut b) = completed_swing_with_another_pet_still_chasing();
    swing(&mut b);
    frames(&mut a, 24);
    frames(&mut b, 20);
    assert_eq!(b.act, Rest);

    tap(&mut b);
    frames(&mut a, 20);
    frames(&mut b, 20);
    assert_eq!(habits(&mut a).model.outcomes(), (0, 0));
    assert_eq!(habits(&mut b).model.outcomes(), (0, 0));
}

#[test]
fn opposite_experience_changes_only_its_own_window_and_lasts_until_close() {
    let mut session = Session::default();
    let [mut a, mut b] = [(); 2].map(|_| session.join());
    for r in 0..16 {
        for (g, game) in GAMES.into_iter().enumerate() {
            for (p, action) in [Stand, Watch].into_iter().enumerate() {
                let cell = g * 2 + p;
                let often = matches!(cell % 4, 0 | 3);
                let yes = (7 * r + 3 * cell) % 16 < if often { 12 } else { 4 };
                let sample = Sample { game, action };
                a.model.observe(sample, yes);
                b.model.observe(sample, !yes);
            }
        }
    }
    for (i, game) in GAMES.into_iter().enumerate() {
        let (left, learn_left) = a.model.pick(game, 0.5);
        let (right, learn_right) = b.model.pick(game, 0.5);
        assert_eq!(left, if i % 2 == 0 { Stand } else { Watch });
        assert_ne!(left, right);
        assert!(learn_left.is_none() && learn_right.is_none());
        let trials = (0..1000).map(|n| a.model.pick(game, n as f32 / 1000.));
        let mut probes = [0usize; 2];
        for (pose, sample) in trials {
            if sample.is_some() {
                probes[usize::from(pose == Watch)] += 1;
            }
        }
        assert!(probes[0].abs_diff(probes[1]) <= 1 && probes[0] > 0);
    }
    drop(a);
    let fresh = session.join();
    assert_eq!(fresh.model.outcomes(), (0, 0));
    assert_eq!(b.model.outcomes(), (64, 128));
    assert!(fresh.model.pick(Game::Pat, 0.5).1.is_some());
}

#[test]
fn one_sided_evidence_keeps_the_neutral_policy() {
    let mut m = Model::default();
    for action in [Stand, Watch] {
        for _ in 0..10 {
            m.observe(
                Sample {
                    game: Game::Pat,
                    action,
                },
                true,
            );
        }
        assert_eq!(m.pick(Game::Pat, 0.499).0, Stand);
        assert_eq!(m.pick(Game::Pat, 0.5).0, Watch);
    }
}
