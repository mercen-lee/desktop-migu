//! Does the next interaction depend on how she waited after this game?
//! One small, online Bernoulli model per pet. No event history.
use super::Game;
use crate::brain::{Action, RANDOM_STEPS};

#[derive(Default, Clone, Copy)]
struct Counts {
    yes: u32,
    total: u32,
}

impl Counts {
    // Beta(1, 1) prior. Even an untried posture has a finite forecast.
    fn rate(self) -> f64 {
        (self.yes as f64 + 1.) / (self.total as f64 + 2.)
    }
    fn add(&mut self, followed: bool) {
        self.total += 1;
        self.yes += u32::from(followed);
    }
}

#[derive(Default)]
pub(super) struct Model {
    all: Counts,
    game: [Counts; 4],
    pose: [Counts; 2],
    both: [[Counts; 2]; 4],
    // Log likelihood of the observations under each partition, in order.
    weights: [f64; 4],
    gain: [[f64; 2]; 4],
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub game: Game,
    pub action: Action,
}

impl Model {
    #[cfg(test)]
    pub(super) fn outcomes(&self) -> (u32, u32) {
        (self.all.yes, self.all.total)
    }

    fn forecasts(&self, g: usize) -> (f64, [f64; 2]) {
        let all = self.all.rate();
        let game = self.game[g].rate();
        // Mix just the first two forecasts for the baseline. Use their
        // log odds since both weights can underflow in the full mixture.
        let odds = (self.weights[0] - self.weights[1]).exp();
        let baseline = all + (game - all) / (1. + odds);
        let [a, b, c, d] = self.weights.map(f64::exp);
        let common = a * all + b * game;
        let full = [0, 1].map(|p| {
            (common + c * self.pose[p].rate() + d * self.both[g][p].rate()) / (a + b + c + d)
        });
        (baseline, full)
    }

    pub(super) fn observe(&mut self, sample: Sample, followed: bool) {
        let g = sample.game as usize;
        let p = usize::from(sample.action == Action::Watch);
        let (base, full) = self.forecasts(g);
        let log = |q: f64| if followed { q.ln() } else { (-q).ln_1p() };
        let y = f64::from(followed);
        // Score both predictions before either sees this outcome.
        self.gain[g][0] += log(full[p]) - log(base);
        self.gain[g][1] += (base - y).powi(2) - (full[p] - y).powi(2);
        let bins = [
            &mut self.all,
            &mut self.game[g],
            &mut self.pose[p],
            &mut self.both[g][p],
        ];
        for (bin, weight) in bins.into_iter().zip(&mut self.weights) {
            *weight += log(bin.rate());
            bin.add(followed);
        }
        let max = self.weights.into_iter().fold(f64::NEG_INFINITY, f64::max);
        self.weights.iter_mut().for_each(|w| *w -= max);
    }

    fn standing(&self, game: Game) -> f64 {
        let g = game as usize;
        let seen = self.game[g];
        if self.both[g].iter().any(|v| v.total == 0)
            || seen.yes == 0
            || seen.yes == seen.total
            || self.gain[g].iter().any(|&improvement| improvement <= 0.)
        {
            return 0.5;
        }
        let (_, [s, w]) = self.forecasts(g);
        s / (s + w)
    }

    pub(super) fn pick(&self, game: Game, roll: f32) -> (Action, Option<Sample>) {
        // Round to the brain's 24-bit grid. The equal tails yield the same
        // posture under both the learned and neutral policies. Only those
        // assignments may teach future choices.
        let steps = RANDOM_STEPS as f64;
        let cut = ((self.standing(game) * steps).round().clamp(1., steps - 1.) / steps) as f32;
        let action = if roll < cut {
            Action::Stand
        } else {
            Action::Watch
        };
        let tail = cut.min(1. - cut);
        let probe = roll < tail || roll >= 1. - tail;
        (action, probe.then_some(Sample { game, action }))
    }
}
