use crate::{
    brain::{Action, Action::*},
    gesture::{PAT_GAP, PATTED, SwingProgress},
};

#[cfg(test)]
mod tests;

const LIFT_HEIGHT: f32 = 0.20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Game {
    Pat,
    Swing,
    Lift,
    Poke,
}

enum Stroke {
    Hover,
    Held,
    Released,
}

enum Input {
    // Remember whether motion reached PATTED, even if released before Delight.
    Pat(Stroke, bool),
    Patted { can_show: bool },
    Poke,
    Lift { start_y: Option<f32>, raised: bool },
    Chasing { pursued: bool },
    Swing(SwingProgress),
    Descending(Game),
}

pub(crate) struct Habits {
    input: Option<Input>,
    press_memory: Option<f32>,
    // First and latest moving samples, including the lead-in before recognition.
    pat_motion: Option<(f32, f32)>,
    play_memory: f32,
    memory: f32,
    bias: f32,
    pending: Option<f32>,
    rng: u64,
    solo_since: Option<f32>,
    occluded: bool,
}

impl Habits {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            input: None,
            press_memory: None,
            pat_motion: None,
            play_memory: 0.,
            memory: 0.,
            bias: if seed & 1 == 0 { 0.08 } else { -0.08 },
            pending: None,
            rng: seed.wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15).max(1),
            solo_since: None,
            occluded: false,
        }
    }

    pub(crate) fn set_solo(&mut self, solo: bool, now: f32) {
        if solo {
            self.solo_since.get_or_insert(now);
            return;
        }
        self.solo_since = None;
        if self.press_memory.is_none() {
            self.pat_motion = None;
        }
        if matches!(
            self.input,
            Some(
                Input::Chasing { .. }
                    | Input::Swing(_)
                    | Input::Descending(Game::Swing)
                    | Input::Pat(Stroke::Hover, _)
            )
        ) {
            self.cancel();
        }
    }

    pub(crate) fn was_solo_at(&self, started: f32) -> bool {
        self.solo_since.is_some_and(|since| started >= since)
    }

    pub(crate) fn set_occluded(&mut self, occluded: bool, now: f32) {
        self.occluded = occluded;
        self.cancel();
        if !occluded {
            self.solo_since = self.solo_since.map(|_| now);
        }
    }

    fn begin(&mut self, input: Input, memory: f32) {
        if !self.occluded {
            self.input = Some(input);
            self.play_memory = memory;
        }
    }

    pub(crate) fn press(&mut self) {
        self.cancel_contact();
        self.pending = None;
        self.press_memory = (!self.occluded).then_some(self.memory);
    }

    pub(crate) fn release_contact(&mut self) {
        self.press_memory = None;
        self.pat_motion = None;
        match &mut self.input {
            Some(Input::Pat(stroke @ Stroke::Held, _)) => *stroke = Stroke::Released,
            Some(Input::Patted { can_show }) => {
                let can_show = *can_show;
                self.finish(Game::Pat);
                if !can_show {
                    self.pending = None;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn pat(&mut self, held: bool) {
        self.pending = None;
        match (held, &self.input) {
            (true, Some(Input::Pat(Stroke::Held, _) | Input::Patted { .. }))
            | (false, Some(Input::Pat(Stroke::Hover, _))) => {}
            (true, _) => {
                if let Some(memory) = self.press_memory {
                    self.begin(Input::Pat(Stroke::Held, false), memory);
                } else {
                    self.input = None;
                }
            }
            (false, _) => self.begin(Input::Pat(Stroke::Hover, false), self.memory),
        }
    }

    pub(crate) fn stroke_motion(&mut self, t: f32) {
        if self.occluded || (self.press_memory.is_none() && !self.was_solo_at(t)) {
            return;
        }
        let (start, last) = self.pat_motion.get_or_insert((t, t));
        if t < *last || t - *last > PAT_GAP {
            *start = t;
        }
        *last = t;
        if t >= *start + PATTED
            && let Some(Input::Pat(Stroke::Hover | Stroke::Held, long_enough)) = &mut self.input
        {
            *long_enough = true;
        }
    }

    pub(crate) fn poke(&mut self) {
        if let Some(memory) = self.press_memory {
            self.begin(Input::Poke, memory);
        }
    }

    pub(crate) fn grab(&mut self) {
        if let Some(memory) = self.press_memory
            && !matches!(
                self.input,
                Some(Input::Pat(Stroke::Held, _) | Input::Patted { .. })
            )
        {
            self.begin(
                Input::Lift {
                    start_y: None,
                    raised: false,
                },
                memory,
            );
        } else {
            self.input = None;
        }
    }

    pub(crate) fn lift_at(&mut self, before_y: f32, y: f32, pointer_rise: f32) {
        if let Some(Input::Lift { start_y, raised }) = &mut self.input {
            // Start from the visible pose, including any height from the hop.
            let start_y = *start_y.get_or_insert(before_y);
            *raised |= start_y.is_finite()
                && y.is_finite()
                && y > start_y + LIFT_HEIGHT
                && pointer_rise.is_finite()
                && pointer_rise > LIFT_HEIGHT;
        }
    }

    pub(crate) fn relocate(&mut self, dy: f32) {
        if let Some(Input::Lift {
            start_y: Some(start_y),
            ..
        }) = &mut self.input
        {
            *start_y += dy;
        }
    }

    pub(crate) fn call(&mut self, confirmed: bool) {
        self.pending = None;
        if confirmed {
            self.begin(Input::Chasing { pursued: false }, self.memory);
        } else {
            self.input = None;
        }
    }

    pub(crate) fn uncertain_pointer(&mut self) {
        self.pat_motion = None;
        if matches!(self.input, Some(Input::Chasing { .. } | Input::Swing(_))) {
            self.input = None;
        }
    }

    pub(crate) fn lean(&mut self, sway: f32) {
        if let Some(Input::Swing(progress)) = &mut self.input {
            progress.sample(sway);
        }
    }

    pub(crate) fn release_grip(&mut self) {
        self.input = match &self.input {
            Some(Input::Lift { raised: true, .. }) => Some(Input::Descending(Game::Lift)),
            Some(Input::Swing(progress)) if progress.complete() => {
                Some(Input::Descending(Game::Swing))
            }
            _ => None,
        }
    }

    pub(crate) fn transition(&mut self, from: Action, to: Action) {
        use Input as I;
        match (&mut self.input, from, to) {
            (_, _, Bump | Stamp | Sulk | Cry | Brush | Fix) => self.cancel(),
            (None, Delight, Watch | Stand) => {}
            (None, _, _) => self.pending = None,
            (Some(I::Pat(..)), _, Pat) => {}
            (Some(I::Pat(_, false)), Pat, Delight) => self.interrupt_reaction(),
            (Some(I::Pat(stroke, true)), Pat, Delight) => match stroke {
                Stroke::Held => self.input = Some(I::Patted { can_show: true }),
                Stroke::Hover | Stroke::Released => self.finish(Game::Pat),
            },
            (Some(I::Patted { .. }), Delight, Watch | Stand) => {}
            (Some(I::Patted { .. }), _, Hold | Poke | Hang) => self.cancel(),
            (Some(I::Patted { can_show }), _, _) => *can_show = false,
            (Some(I::Poke), _, Poke) | (Some(I::Lift { .. }), _, Hold) => {}
            (Some(I::Poke), Poke, Rest | Stand) => self.finish(Game::Poke),
            (Some(I::Chasing { pursued: true }), Tiptoe | Leap, Hang) => {
                self.input = Some(I::Swing(SwingProgress::default()));
            }
            (
                Some(I::Chasing { pursued }),
                _,
                Notice | Rise | Chase | Trip | Tiptoe | Leap | Pant,
            ) => {
                *pursued |= to == Chase;
            }
            (Some(I::Descending(Game::Lift)), Hold, Drop)
            | (Some(I::Descending(Game::Swing)), Hang, Drop)
            | (Some(I::Descending(_)), Drop, Land) => {}
            (Some(I::Descending(game)), Land, Rest) => {
                let game = *game;
                self.finish(game);
            }
            _ => self.cancel(),
        }
    }

    fn finish(&mut self, game: Game) {
        let x = match game {
            Game::Pat | Game::Poke => -1.,
            Game::Lift | Game::Swing => 1.,
        };
        let before = if self.input.take().is_some() {
            self.play_memory
        } else {
            self.memory
        };
        // Use the memory at the start of play for its posture. Learn from
        // each completion in the order the reactions actually finish.
        self.pending = Some(0.50 + 0.25 * before + self.bias * x);
        self.memory = 0.8 * self.memory + 0.2 * x;
    }

    pub(crate) fn choose(&mut self, eligible: bool) -> Option<Action> {
        let chance = self.pending.take()?;
        if !eligible || self.press_memory.is_some() {
            return None;
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let roll = (self.rng >> 40) as f32 / (1 << 24) as f32;
        Some(if roll < chance { Stand } else { Watch })
    }

    pub(crate) fn cancel_contact(&mut self) {
        self.press_memory = None;
        self.pat_motion = None;
        // Losing the pointer can follow a normal release. Let the reaction
        // finish if the hand already let go.
        if !matches!(
            self.input,
            Some(Input::Poke | Input::Descending(_) | Input::Pat(Stroke::Released, _))
        ) {
            self.input = None;
        }
    }

    // Discard the old reaction without losing the new hand's starting memory.
    pub(crate) fn interrupt_reaction(&mut self) {
        self.input = None;
        self.pending = None;
    }

    pub(crate) fn cancel(&mut self) {
        self.interrupt_reaction();
        self.press_memory = None;
        self.pat_motion = None;
    }
}
