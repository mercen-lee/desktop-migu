//! Window-local habits. Only attribution of the shared pointer spans windows.
use crate::{
    brain::{Action, Action::*},
    gesture::{PATTED, SwingProgress},
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

mod model;
use model::{Model, Sample};
#[cfg(test)]
mod tests;

const FOLLOW: Duration = Duration::from_secs(8);
const FRAME_GAP: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Game {
    Pat,
    Swing,
    Lift,
    Poke,
}

enum Input {
    Pressed,
    Stroking,
    Lifting,
    Tapping,
    Chasing,
    Swinging(SwingProgress),
}

// Only one pet can be credited for a shared pointer. A summon can start
// several chases. Settle the turn only once every contender has finished.
#[derive(Default, Clone, Copy)]
enum Turn {
    #[default]
    Free,
    Skip,
    Ready(Game, Instant),
    PendingFrame {
        serial: u64,
        action: Action,
        probe: Option<Sample>,
    },
    Watching(Sample),
    Answering(Sample),
    Answered(Sample),
}

#[derive(Default)]
struct Cursor {
    active: usize,
    call: bool,
    caught: bool,
    // Zero while the recipient is unknown. Never used as model input.
    owner: u64,
    turn: Turn,
    guard: Option<Instant>,
    // A different window can start a turn before the owner submits its
    // next frame. Only that owner can confirm uninterrupted visibility.
    expired: Option<(u64, Sample)>,
}

#[derive(Default)]
pub(crate) struct Session {
    cursor: Rc<RefCell<Cursor>>,
    next: u64,
}

pub(crate) struct Habits {
    id: u64,
    cursor: Rc<RefCell<Cursor>>,
    input: Option<Input>,
    last: Option<Instant>,
    model: Model,
    #[cfg(test)]
    clock: Option<Instant>,
}

impl Session {
    pub(crate) fn join(&mut self) -> Box<Habits> {
        self.next += 1;
        Box::new(Habits {
            id: self.next,
            cursor: self.cursor.clone(),
            input: None,
            last: None,
            model: Model::default(),
            #[cfg(test)]
            clock: None,
        })
    }
}

impl Habits {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(t) = self.clock {
            return t;
        }
        Instant::now()
    }

    fn visible(&self, now: Instant) -> bool {
        self.last.is_some_and(|t| now >= t && now - t <= FRAME_GAP)
    }

    fn begin(&mut self, input: Input) {
        let now = self.now();
        if !self.visible(now) {
            self.hide();
            return;
        }
        let mut c = self.cursor.borrow_mut();
        let call = matches!(input, Input::Chasing);
        if c.active == 0 {
            c.call = call;
            c.caught = false;
            // Classify a reply on press, even if the lift ends much later.
            c.turn = match (c.turn, c.guard.is_some_and(|end| now < end)) {
                (Turn::Watching(sample), true) => Turn::Answering(sample),
                (_, true) | (Turn::PendingFrame { .. }, _) => Turn::Skip,
                _ => {
                    if let Turn::Watching(sample) = c.turn {
                        if c.owner == self.id {
                            self.model.observe(sample, false);
                        } else {
                            c.expired = Some((c.owner, sample));
                        }
                    }
                    c.owner = 0;
                    c.guard = None;
                    Turn::Free
                }
            };
        } else if !(call && c.call) {
            c.turn = Turn::Skip;
        }
        if self.input.replace(input).is_none() {
            c.active += 1;
        }
    }

    pub(crate) fn press(&mut self) {
        self.begin(Input::Pressed);
    }

    pub(crate) fn release(&mut self) {
        if matches!(self.input, Some(Input::Pressed)) {
            self.finish(None);
        }
    }

    pub(crate) fn pat(&mut self) {
        if matches!(self.input, Some(Input::Pressed)) {
            self.input = Some(Input::Stroking);
        } else {
            self.begin(Input::Stroking);
        }
    }

    pub(crate) fn call(&mut self) {
        if !matches!(self.input, Some(Input::Chasing)) {
            self.begin(Input::Chasing);
        }
    }

    fn finish(&mut self, game: Option<Game>) {
        let Some(input) = self.input.take() else {
            return;
        };
        let now = self.now();
        let mut c = self.cursor.borrow_mut();
        c.active -= 1;
        // A pet that never reached the cursor cannot own or veto the swing.
        if matches!(input, Input::Chasing) {
            return;
        }
        c.turn = match (c.turn, game.filter(|_| self.visible(now))) {
            (Turn::Free, Some(game)) => {
                c.owner = self.id;
                Turn::Ready(game, now)
            }
            (Turn::Answering(sample), Some(_)) if c.owner == self.id => {
                if c.active > 0 {
                    Turn::Answered(sample)
                } else {
                    self.model.observe(sample, true);
                    Turn::Free
                }
            }
            _ => Turn::Skip,
        };
    }

    pub(crate) fn transition(&mut self, from: Action, to: Action, elapsed: f32) {
        use Input::*;
        if matches!(to, Bump | Stamp | Sulk | Cry | Brush | Fix) {
            self.cancel();
            return;
        }
        match (&self.input, from, to) {
            (Some(Pressed), _, Hold) => self.input = Some(Lifting),
            (Some(Pressed), _, Poke) => self.input = Some(Tapping),
            (_, _, Hold | Poke) => self.cancel(),
            (Some(Pressed), _, _) | (Some(Stroking), _, Pat) => {}
            (Some(Stroking), Pat, Delight) if elapsed >= PATTED => self.finish(Some(Game::Pat)),
            (Some(Tapping), Poke, Rest | Stand) => self.finish(Some(Game::Poke)),
            (Some(Chasing), Tiptoe | Leap, Hang) => {
                let mut c = self.cursor.borrow_mut();
                if c.caught {
                    c.turn = Turn::Skip;
                }
                c.caught = true;
                self.input = Some(Swinging(SwingProgress::default()));
            }
            (Some(Chasing), _, Notice | Rise | Chase | Trip | Tiptoe | Leap | Pant) => {}
            (Some(Swinging(_)), Hang, Drop)
            | (Some(Lifting), Hold, Drop)
            | (Some(Swinging(_) | Lifting), Drop, Land) => {}
            (Some(Swinging(s)), Land, Rest) if s.complete() => self.finish(Some(Game::Swing)),
            (Some(Lifting), Land, Rest) => self.finish(Some(Game::Lift)),
            (Some(_), _, _) => self.finish(None),
            _ => {}
        }
    }

    pub(crate) fn lean(&mut self, sway: f32) {
        if let Some(Input::Swinging(s)) = &mut self.input {
            s.sample(sway);
        }
    }

    pub(crate) fn cancel(&mut self) {
        let mut c = self.cursor.borrow_mut();
        if c.expired.is_some_and(|(id, _)| id == self.id) {
            c.expired = None;
        }
        let input = self.input.take();
        if input.is_some() {
            c.active -= 1;
        }
        if c.owner == self.id || input.is_some_and(|i| !matches!(i, Input::Chasing)) {
            c.turn = Turn::Skip;
        }
    }

    pub(crate) fn hide(&mut self) {
        self.cancel();
        self.last = None;
    }

    pub(crate) fn choose(&self, serial: u64, roll: impl FnOnce() -> f32) -> Option<Action> {
        let mut c = self.cursor.borrow_mut();
        let Turn::Ready(game, end) = c.turn else {
            return None;
        };
        if c.owner != self.id || c.active > 0 {
            return None;
        }
        let now = self.now();
        if !self.visible(now) || now >= end + FOLLOW {
            c.turn = Turn::Skip;
            return None;
        }
        let (action, probe) = self.model.pick(game, roll());
        c.turn = Turn::PendingFrame {
            serial,
            action,
            probe,
        };
        Some(action)
    }

    // Called only after the renderer submitted the current pose. A missing
    // first frame or an interrupted window is not evidence of no response.
    pub(crate) fn presented(&mut self, serial: u64, action: Action) {
        let now = self.now();
        if !self.visible(now) {
            self.cancel();
        }
        self.last = Some(now);
        let mut c = self.cursor.borrow_mut();
        if let Some((owner, sample)) = c.expired
            && owner == self.id
        {
            c.expired = None;
            self.model.observe(sample, false);
        }
        if c.owner != self.id || c.active != 0 {
            return;
        }
        match c.turn {
            Turn::PendingFrame {
                serial: expected,
                action: target,
                probe,
            } => {
                if serial != expected
                    || !matches!(
                        (target, action),
                        (Stand, Stand | Rise) | (Watch, Watch | Sit)
                    )
                {
                    c.turn = Turn::Skip;
                    return;
                }
                c.guard = Some(now + FOLLOW);
                c.turn = probe.map_or(Turn::Skip, Turn::Watching);
            }
            Turn::Watching(sample) if c.guard.is_some_and(|until| now >= until) => {
                self.model.observe(sample, false);
                c.turn = Turn::Free;
            }
            Turn::Answered(sample) => {
                self.model.observe(sample, true);
                c.turn = Turn::Free;
            }
            _ => {}
        }
    }
}

impl std::ops::Drop for Habits {
    fn drop(&mut self) {
        self.cancel();
        let mut c = self.cursor.borrow_mut();
        if c.owner == self.id {
            c.owner = 0;
            c.guard = None;
        }
    }
}
