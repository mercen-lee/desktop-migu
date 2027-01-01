//! The first launch on screen: what its window shows, and how far the words
//! have faded once it is over. The lesson itself lives in lesson.rs.
use crate::{
    brain::ease,
    guide::{Card, Guide, Scene},
    lesson::Lesson,
    pet::Pet,
};
use glam::Vec2;

const FADE: f32 = 0.45;

pub struct Tutorial {
    pub lesson: Lesson,
    pub guide: Guide,
    pub card: Card,
    fade: Option<f32>,
    // The close button of a window without a system frame.
    hot: bool,
    pressed: bool,
}

/// What a press or release on the window's own frame asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Pass,
    Taken,
    Drag,
    Close,
}

impl Tutorial {
    pub fn new(lesson: Lesson, guide: Guide, card: Card) -> Self {
        Self {
            lesson,
            guide,
            card,
            fade: None,
            hot: false,
            pressed: false,
        }
    }

    pub fn open(&self) -> bool {
        self.fade.is_none()
    }

    pub fn dismiss(&mut self) {
        self.fade = Some(0.);
    }

    pub fn moved(&mut self, p: Option<Vec2>) {
        self.hot = p.is_some_and(|p| self.card.on_close(p));
    }

    /// Like any button, it closes when released where it was pressed.
    pub fn button(&mut self, p: Vec2, down: bool) -> Frame {
        self.moved(Some(p));
        if down {
            self.pressed = self.hot;
            return if self.hot {
                Frame::Taken
            } else if self.card.on_handle(p) {
                Frame::Drag
            } else {
                Frame::Pass
            };
        }
        match (std::mem::take(&mut self.pressed), self.hot) {
            (true, true) => Frame::Close,
            (true, false) => Frame::Taken,
            _ => Frame::Pass,
        }
    }

    /// Returns true when the words have vanished.
    pub fn faded(&mut self, dt: f32) -> bool {
        self.fade.as_mut().is_some_and(|t| {
            *t += dt;
            *t >= FADE
        })
    }

    /// The guide draws the scene, so hand both out together.
    pub fn scene(&mut self, pet: &Pet) -> (&mut Guide, Scene<'_>) {
        let teaching = self.fade.is_none();
        let scene = Scene {
            card: self.card,
            lesson: &self.lesson,
            demo: teaching.then(|| self.lesson.demo(pet)).flatten(),
            trail: if teaching {
                self.lesson.trail(pet)
            } else {
                vec![]
            },
            closing: self.hot,
            opacity: 1. - ease(self.fade.unwrap_or(0.), 0., FADE),
        };
        (&mut self.guide, scene)
    }
}
