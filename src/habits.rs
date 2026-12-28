//! Window-local habits. Only attribution of the shared pointer spans windows.
use crate::{
    brain::{Action, Action::*},
    gesture::{PATTED, SwingProgress},
};
use std::{
    cell::{Cell, RefCell},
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
    // Provisional while another pet is still chasing and might catch.
    Answered(Sample),
}

type Outcome = (Sample, bool);
// Identifies the owner and carries an outcome until its next visible frame.
type Recipient = Rc<Cell<Option<Outcome>>>;

fn record(model: &mut Model, outcome: Option<Outcome>) {
    if let Some((sample, followed)) = outcome {
        model.observe(sample, followed);
    }
}

#[derive(Default)]
struct Cursor {
    active: usize,
    call: bool,
    caught: bool,
    owner: Option<Recipient>,
    turn: Turn,
    guard: Option<Instant>,
}

impl Cursor {
    fn owns(&self, recipient: &Recipient) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| Rc::ptr_eq(owner, recipient))
    }

    fn settle(&mut self, now: Instant, recipient: &Recipient) -> Option<Outcome> {
        if self.active != 0 {
            return None;
        }
        let outcome = match self.turn {
            Turn::Watching(sample) if self.guard.is_some_and(|end| now >= end) => (sample, false),
            Turn::Answered(sample) => (sample, true),
            _ => return None,
        };
        let owner = self.owner.as_ref()?;
        self.turn = Turn::Free;
        if Rc::ptr_eq(owner, recipient) {
            Some(outcome)
        } else {
            // Another observation requires a frame from the owner first.
            debug_assert!(owner.get().is_none());
            owner.set(Some(outcome));
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct Session {
    cursor: Rc<RefCell<Cursor>>,
}

pub(crate) struct Habits {
    recipient: Recipient,
    cursor: Rc<RefCell<Cursor>>,
    input: Option<Input>,
    last: Option<Instant>,
    model: Model,
    #[cfg(test)]
    clock: Option<Instant>,
}

impl Session {
    pub(crate) fn join(&mut self) -> Box<Habits> {
        Box::new(Habits {
            recipient: Recipient::default(),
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
        record(&mut self.model, c.settle(now, &self.recipient));
        let call = matches!(input, Input::Chasing);
        if c.active == 0 {
            c.call = call;
            c.caught = false;
            // Classify a reply on press, even if the lift ends much later.
            c.turn = match (c.turn, c.guard.is_some_and(|end| now < end)) {
                (Turn::Watching(sample), true) => Turn::Answering(sample),
                (_, true) | (Turn::PendingFrame { .. }, _) => Turn::Skip,
                _ => {
                    c.owner = None;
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
                c.owner = Some(self.recipient.clone());
                Turn::Ready(game, now)
            }
            (Turn::Answering(sample), Some(_)) if c.owns(&self.recipient) => Turn::Answered(sample),
            _ => Turn::Skip,
        };
        record(&mut self.model, c.settle(now, &self.recipient));
    }

    pub(crate) fn transition(&mut self, from: Action, to: Action, elapsed: f32) {
        use Input::*;
        match (&self.input, from, to) {
            (None, Run | Skip, Bump) => {}
            (_, _, Bump | Stamp | Sulk | Cry | Brush | Fix) => self.cancel(),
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
        let input = self.input.take();
        if input.is_some() {
            c.active -= 1;
        }
        if c.owns(&self.recipient) || input.is_some_and(|i| !matches!(i, Input::Chasing)) {
            c.turn = Turn::Skip;
        }
    }

    pub(crate) fn hide(&mut self) {
        self.cancel();
        self.recipient.set(None);
        self.last = None;
    }

    pub(crate) fn choose(&self, serial: u64, roll: impl FnOnce() -> f32) -> Option<Action> {
        let mut c = self.cursor.borrow_mut();
        let Turn::Ready(game, end) = c.turn else {
            return None;
        };
        if !c.owns(&self.recipient) || c.active > 0 {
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
            self.hide();
        }
        self.last = Some(now);
        record(&mut self.model, self.recipient.take());
        let mut c = self.cursor.borrow_mut();
        if !c.owns(&self.recipient) || c.active != 0 {
            return;
        }
        record(&mut self.model, c.settle(now, &self.recipient));
        if let Turn::PendingFrame {
            serial: expected,
            action: target,
            probe,
        } = c.turn
        {
            if serial == expected
                && matches!(
                    (target, action),
                    (Stand, Stand | Rise) | (Watch, Watch | Sit)
                )
            {
                c.guard = Some(now + FOLLOW);
                c.turn = probe.map_or(Turn::Skip, Turn::Watching);
            } else {
                c.turn = Turn::Skip;
            }
        }
    }
}

impl std::ops::Drop for Habits {
    fn drop(&mut self) {
        self.hide();
        let mut c = self.cursor.borrow_mut();
        if c.owns(&self.recipient) {
            c.owner = None;
            c.guard = None;
        }
    }
}
