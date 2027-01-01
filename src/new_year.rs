//! The one local midnight that welcomes 2027. Negative milliseconds count
//! down to it. A suspended animation clock must never delay the fireworks.
use crate::{
    brain::Action, foley::Sound, guide::new_year::Show, pet::Pet, rig::Outfit, settings::Appearance,
};

const COUNT: i32 = 10_000;
const END: i32 = 4_300;
pub const BURSTS: [i32; 5] = [0, 460, 1430, 2070, 2960];

pub fn seconds_left(ms: i32) -> usize {
    ((-ms).max(0) as u32).div_ceil(1000) as usize
}

/// The show lasts seconds, the automatic outfit lasts a day, and the
/// wardrobe choice stays available from that local midnight onward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calendar {
    pub day: bool,
    pub event: Option<i32>,
    sheep_unlocked: bool,
}

impl Calendar {
    pub fn at(year: i32, month: i32, day: i32, hour: i32, minute: i32, sec: i32, ms: i32) -> Self {
        let offset = match (year, month, day, hour, minute) {
            (2026, 12, 31, 23, 59) => (sec - 60) * 1000 + ms,
            (2027, 1, 1, 0, 0) => sec * 1000 + ms,
            _ => END,
        };
        Self {
            day: (year, month, day) == (2027, 1, 1),
            event: (-COUNT..END).contains(&offset).then_some(offset),
            sheep_unlocked: year >= 2027,
        }
    }

    pub fn allows(self, outfit: Outfit) -> bool {
        outfit != Outfit::Sheep || self.sheep_unlocked
    }

    /// Preload the sheep model during the countdown without changing the
    /// selection or interrupting an outfit change in the fitting room.
    pub fn prepare(self, look: &mut Appearance, wearing: Outfit) -> Outfit {
        look.update_new_year(self);
        if self.event.is_some_and(|ms| ms < 0) && look.outfit == wearing {
            Outfit::Sheep
        } else {
            look.outfit
        }
    }
}

pub fn calendar() -> Calendar {
    local_time().unwrap_or_default()
}

#[cfg(unix)]
fn local_time() -> Option<Calendar> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    // Include January 1 in every time zone without a lookup on ordinary days.
    const MIDNIGHT_UTC: u64 = 1_798_761_600;
    if !(MIDNIGHT_UTC - 86_400..MIDNIGHT_UTC + 2 * 86_400).contains(&now.as_secs()) {
        return Some(Calendar {
            sheep_unlocked: now.as_secs() >= MIDNIGHT_UTC,
            ..Calendar::default()
        });
    }
    let seconds = now.as_secs() as libc::time_t;
    let mut local = std::mem::MaybeUninit::uninit();
    // SAFETY: localtime_r writes the provided tm on success.
    let t = unsafe {
        if libc::localtime_r(&seconds, local.as_mut_ptr()).is_null() {
            return None;
        }
        local.assume_init()
    };
    Some(Calendar::at(
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec,
        now.subsec_millis() as i32,
    ))
}

#[cfg(windows)]
fn local_time() -> Option<Calendar> {
    #[repr(C)]
    #[derive(Default)]
    struct LocalTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millis: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(t: *mut LocalTime);
    }
    let mut t = LocalTime::default();
    // SAFETY: the destination matches the Windows SYSTEMTIME layout.
    unsafe { GetLocalTime(&mut t) };
    Some(Calendar::at(
        t.year.into(),
        t.month.into(),
        t.day.into(),
        t.hour.into(),
        t.minute.into(),
        t.second.into(),
        t.millis.into(),
    ))
}

#[cfg(not(any(unix, windows)))]
fn local_time() -> Option<Calendar> {
    None
}

/// One set of cues per desktop. The first participating pet to reach each
/// beat plays it, even if a different pet was free on the preceding beat.
#[derive(Default)]
pub struct Sounds {
    calls: usize,
    cheered: bool,
    bursts: usize,
}

#[derive(Default)]
pub struct NewYear {
    pub show: Option<Show>,
    latest: Option<i32>,
}

impl NewYear {
    /// The animation loop can skip a beat or redraw one many times. The
    /// digit, take and body movement all follow the same wall-clock sample.
    pub fn advance(&mut self, time: Option<i32>, pet: &mut Pet, sounds: &mut Sounds) -> bool {
        let Some(ms) = time else {
            pet.brain.countdown = None;
            return self.show.take().is_some();
        };
        let last = self.latest.unwrap_or(-COUNT - 1);
        self.latest = Some(last.max(ms));
        let left = seconds_left(ms);
        // Keep direct play, falls and ledge contacts intact. When free, she
        // counts in place, seated or standing as she was before the event.
        let free = pet.can_change_outfit() && !pet.brain.dizzy() && !pet.brain.manual;
        let b = &mut pet.brain;
        if ms < 0 && free && b.act.calm() {
            if b.countdown.is_none() {
                b.enter(if b.seated {
                    Action::Rest
                } else {
                    Action::Stand
                });
            }
            b.countdown = Some(ms);
            let beat = 10 - left;
            if beat >= sounds.calls && last < -(left as i32) * 1000 && ms.rem_euclid(1000) < 650 {
                pet.voice.count(beat);
                sounds.calls = beat + 1;
            }
        } else if free && b.act.calm() && last < 0 && (0..1000).contains(&ms) {
            b.enter(Action::Delight);
            b.countdown = Some(ms);
        } else if b.act == Action::Delight && b.countdown.is_some() && (0..3500).contains(&ms) {
            b.countdown = Some(ms);
        } else {
            b.countdown = None;
        }
        if ms >= 0 {
            if !sounds.cheered && b.countdown.is_some() && (150..450).contains(&ms) {
                pet.voice.cheer();
                sounds.cheered = true;
            }
            for (i, at) in BURSTS.into_iter().enumerate().skip(sounds.bursts) {
                if last < at && (at..at + 300).contains(&ms) {
                    sounds.bursts = i + 1;
                    let gain = if i == 0 { 0.94 } else { 0.58 };
                    pet.effects
                        .sound(Sound::Firework, gain, [1., 1.14, 0.91, 1.08, 0.96][i]);
                }
            }
        }
        self.show.get_or_insert_default().ms = ms;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio, render::View, rig::Rig, voice::TAKES};

    #[test]
    fn one_local_midnight_and_ten_whole_seconds() {
        assert_eq!(Calendar::at(2026, 12, 31, 23, 59, 49, 999).event, None);
        for n in 1..=10 {
            for fraction in [0, 1, 999] {
                let ms = Calendar::at(2026, 12, 31, 23, 59, 60 - n, fraction)
                    .event
                    .unwrap();
                assert_eq!(seconds_left(ms), n as usize);
            }
        }
        assert_eq!(Calendar::at(2027, 1, 1, 0, 0, 0, 0).event, Some(0));
        assert_eq!(seconds_left(0), 0);
        assert_eq!(Calendar::at(2027, 1, 1, 0, 0, 4, 299).event, Some(END - 1));
        assert_eq!(Calendar::at(2027, 1, 1, 0, 0, 4, 300).event, None);
        assert_eq!(Calendar::at(2027, 12, 31, 23, 59, 50, 0).event, None);
        assert_eq!(Calendar::at(2026, 1, 1, 0, 0, 0, 0).event, None);
        assert_eq!(Calendar::at(2027, 1, 1, 0, 1, 0, 0).event, None);
    }

    #[test]
    fn sheep_is_prepared_early_but_only_worn_on_new_years_day() {
        let last = Calendar::at(2026, 12, 31, 23, 59, 59, 999);
        let midnight = Calendar::at(2027, 1, 1, 0, 0, 0, 0);
        let evening = Calendar::at(2027, 1, 1, 23, 59, 59, 999);
        let next = Calendar::at(2027, 1, 2, 0, 0, 0, 0);
        for outfit in [Outfit::Default, Outfit::Santa] {
            let mut look = Appearance::default();
            look.select_outfit(outfit, false);
            assert_eq!(last.prepare(&mut look, outfit), Outfit::Sheep);
            assert_eq!(look.outfit, outfit);
            assert_eq!(midnight.prepare(&mut look, outfit), Outfit::Sheep);
            assert_eq!(look.outfit, Outfit::Sheep);
            assert_eq!(evening.prepare(&mut look, Outfit::Sheep), Outfit::Sheep);
            assert_eq!(evening.event, None);
            assert_eq!(next.prepare(&mut look, Outfit::Sheep), outfit);
            assert_eq!(look.outfit, outfit);
        }
        let mut look = Appearance::default();
        look.select_outfit(Outfit::Santa, false);
        assert_eq!(last.prepare(&mut look, Outfit::Default), Outfit::Santa);
        assert_eq!(evening.prepare(&mut look, Outfit::Santa), Outfit::Sheep);
        look.select_outfit(Outfit::Default, true);
        assert_eq!(evening.prepare(&mut look, Outfit::Sheep), Outfit::Default);
        assert_eq!(next.prepare(&mut look, Outfit::Default), Outfit::Default);
    }

    #[test]
    fn sheep_unlocks_at_local_midnight_and_stays_in_the_catalog() {
        let last = Calendar::at(2026, 12, 31, 23, 59, 59, 999);
        assert!(last.allows(Outfit::Default));
        assert!(last.allows(Outfit::Santa));
        assert!(!last.allows(Outfit::Sheep));
        for time in [
            Calendar::at(2027, 1, 1, 0, 0, 0, 0),
            Calendar::at(2027, 1, 2, 0, 0, 0, 0),
            Calendar::at(2028, 2, 29, 12, 0, 0, 0),
        ] {
            assert!(time.allows(Outfit::Sheep));
        }
    }

    #[test]
    fn ten_calls_then_joy_and_independent_bursts() -> anyhow::Result<()> {
        let rig = &Rig::for_outfit(Outfit::Sheep)?;
        let mut pet = Pet::new(rig, 42, View::new(1024, 704, 1.).limits());
        let mut event = NewYear::default();
        let mut sounds = Sounds::default();
        let mut calls = Vec::new();
        let mut pops = Vec::new();
        let mut open_mouth = [false; 10];
        let mut smiled = false;
        for ms in (-COUNT..END).step_by(50) {
            let voice = pet.voice.cue;
            let prop = pet.effects.cue;
            pet.step(rig);
            assert!(event.advance(Some(ms), &mut pet, &mut sounds));
            if ms < 0 {
                if voice != pet.voice.cue
                    && let Some(take) = pet.voice.playing()
                {
                    assert!(TAKES[take].text.starts_with('밐'));
                    calls.push(ms);
                }
                open_mouth[seconds_left(ms) - 1] |= pet.drawing.speech > 0.1;
            } else if ms < 3500 {
                assert_eq!(pet.brain.act, Action::Delight);
                smiled |= pet.drawing.face[0] == 1.;
            }
            if prop != pet.effects.cue && pet.effects.cue.sound() == Some(Sound::Firework) {
                pops.push(ms);
            }
            let playing = (pet.voice.cue, pet.effects.cue);
            event.advance(Some(ms), &mut pet, &mut sounds);
            assert_eq!(playing, (pet.voice.cue, pet.effects.cue));
        }
        assert_eq!(calls, (-COUNT..0).step_by(1000).collect::<Vec<_>>());
        assert!(open_mouth.into_iter().all(|open| open));
        assert!(smiled);
        assert_eq!(pops, BURSTS.map(|t| ((t + 49) / 50) * 50));
        assert!(event.advance(None, &mut pet, &mut sounds));
        assert!(!event.advance(None, &mut pet, &mut sounds));
        assert!(event.show.is_none() && pet.brain.countdown.is_none());
        Ok(())
    }

    #[test]
    fn companions_share_the_count_cheer_and_fireworks_even_during_a_grab() -> anyhow::Result<()> {
        let rig = &Rig::load()?;
        let mut pets = [42, 19].map(|seed| Pet::new(rig, seed, View::new(1024, 704, 1.).limits()));
        let mut events = [NewYear::default(), NewYear::default()];
        let mut sounds = Sounds::default();
        let mut calls = Vec::new();
        let mut cheers = Vec::new();
        let mut pops = Vec::new();
        for ms in (-COUNT..END).step_by(50) {
            if ms == -7000 {
                pets[0].brain.enter(Action::Hold);
            } else if ms == -3550 {
                pets[0].brain.enter(Action::Stand);
            }
            for i in 0..2 {
                let pet = &mut pets[i];
                let voice = pet.voice.cue;
                let prop = pet.effects.cue;
                pet.step(rig);
                events[i].advance(Some(ms), pet, &mut sounds);
                if voice != pet.voice.cue && pet.voice.playing().is_some() {
                    if ms < 0 && pet.brain.countdown.is_some() {
                        calls.push((ms, i));
                    } else if ms >= 0 && pet.brain.act == Action::Delight {
                        cheers.push(ms);
                    }
                }
                if prop != pet.effects.cue && pet.effects.cue.sound() == Some(Sound::Firework) {
                    pops.push(ms);
                }
                if (0..3500).contains(&ms) {
                    assert_eq!(pet.brain.act, Action::Delight);
                }
            }
        }
        assert_eq!(cheers.len(), 1, "cheers at {cheers:?}");
        let expected = (-COUNT..0)
            .step_by(1000)
            .map(|ms| (ms, usize::from((-7000..-3550).contains(&ms))))
            .collect::<Vec<_>>();
        assert_eq!(calls, expected);
        assert_eq!(pops, BURSTS.map(|t| ((t + 49) / 50) * 50));
        Ok(())
    }

    #[test]
    fn skipping_seconds_and_grabbing_mid_count_do_not_queue_or_steal_input() -> anyhow::Result<()> {
        let rig = &Rig::load()?;
        let mut p = Pet::new(rig, 51, View::new(1024, 704, 1.).limits());
        let mut event = NewYear::default();
        let mut sounds = Sounds::default();
        p.brain.enter(Action::Stand);
        event.advance(Some(-4200), &mut p, &mut sounds);
        assert_eq!(seconds_left(event.show.as_ref().unwrap().ms), 5);
        assert!(p.voice.playing().is_none());
        event.advance(Some(-1950), &mut p, &mut sounds);
        let cue = p.voice.cue;
        assert!(cue.take().is_some());
        event.advance(Some(-3000), &mut p, &mut sounds);
        assert_eq!(p.voice.cue, cue);
        p.brain.enter(Action::Hold);
        event.advance(Some(-1000), &mut p, &mut sounds);
        event.advance(Some(26), &mut p, &mut sounds);
        assert_eq!(p.brain.act, Action::Hold);
        assert!(p.brain.countdown.is_none());
        assert_eq!(p.voice.cue, cue);
        assert_eq!(p.effects.cue.sound(), Some(Sound::Firework));
        let mix = audio::Mix::for_output(&p, true, false);
        assert_eq!((mix.volume, mix.effects), (0., 0.));
        Ok(())
    }
}
