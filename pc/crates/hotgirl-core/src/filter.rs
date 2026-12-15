//! One Euro filter (Casiez, Roussel, Vogel, CHI 2012) for a 2D point.
//!
//! A low-pass filter whose cutoff rises with speed: at rest the cutoff is
//! `min_cutoff` and the jitter is removed; when the point moves fast the
//! cutoff grows by `beta` × speed and the lag stays small. The speed is the
//! length of the 2D velocity, so both axes are filtered alike.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OneEuroParams {
    /// Cutoff at rest, Hz. Lower = steadier, more lag at slow speed.
    pub min_cutoff: f64,
    /// Cutoff increase per unit of speed (Hz per unit/s). Higher = less lag
    /// in fast moves.
    pub beta: f64,
    /// Cutoff of the speed estimate, Hz.
    pub d_cutoff: f64,
}

impl Default for OneEuroParams {
    /// Tuned for screen pixels: speed in px/s.
    fn default() -> Self {
        Self {
            min_cutoff: 1.0,
            beta: 0.01,
            d_cutoff: 1.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OneEuro2 {
    pub params: OneEuroParams,
    state: Option<State>,
}

#[derive(Debug, Clone, Copy)]
struct State {
    t: f64,
    x: [f64; 2],
    dx: [f64; 2],
}

/// After a pause this long the filter starts over instead of sliding.
const RESET_AFTER_S: f64 = 0.5;

fn alpha(cutoff: f64, dt: f64) -> f64 {
    let tau = 1.0 / (2.0 * PI * cutoff);
    1.0 / (1.0 + tau / dt)
}

impl OneEuro2 {
    pub fn new(params: OneEuroParams) -> Self {
        Self {
            params,
            state: None,
        }
    }

    pub fn reset(&mut self) {
        self.state = None;
    }

    /// Filters `x` measured at time `t` (seconds, increasing).
    pub fn filter(&mut self, t: f64, x: [f64; 2]) -> [f64; 2] {
        let Some(s) = self.state else {
            self.state = Some(State { t, x, dx: [0.0; 2] });
            return x;
        };
        let dt = t - s.t;
        if dt > RESET_AFTER_S {
            self.state = Some(State { t, x, dx: [0.0; 2] });
            return x;
        }
        if dt.is_nan() || dt <= 0.0 {
            return s.x;
        }
        let p = self.params;
        let ad = alpha(p.d_cutoff, dt);
        let mut dx = [0.0; 2];
        for k in 0..2 {
            let raw = (x[k] - s.x[k]) / dt;
            dx[k] = s.dx[k] + ad * (raw - s.dx[k]);
        }
        let speed = dx[0].hypot(dx[1]);
        let a = alpha(p.min_cutoff + p.beta * speed, dt);
        let mut out = [0.0; 2];
        for k in 0..2 {
            out[k] = s.x[k] + a * (x[k] - s.x[k]);
        }
        self.state = Some(State { t, x: out, dx });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jitter(i: usize) -> f64 {
        // Deterministic ±3 px pseudo-noise.
        ((i * 7919 % 13) as f64 - 6.0) * 0.5
    }

    #[test]
    fn steadies_a_still_point() {
        let mut f = OneEuro2::new(OneEuroParams::default());
        let mut max_dev: f64 = 0.0;
        for i in 0..240 {
            let t = i as f64 / 120.0;
            let y = f.filter(t, [500.0 + jitter(i), 300.0 - jitter(i + 3)]);
            if i > 60 {
                max_dev = max_dev.max((y[0] - 500.0).abs()).max((y[1] - 300.0).abs());
            }
        }
        assert!(max_dev < 1.0, "{max_dev}");
    }

    #[test]
    fn follows_a_fast_move_with_little_lag() {
        let mut f = OneEuro2::new(OneEuroParams::default());
        // 1500 px/s sweep.
        let mut last = [0.0; 2];
        for i in 0..120 {
            let t = i as f64 / 120.0;
            last = f.filter(t, [1500.0 * t, 0.0]);
        }
        let truth = 1500.0 * 119.0 / 120.0;
        assert!(truth - last[0] < 60.0, "lag {} px", truth - last[0]);
    }

    #[test]
    fn restarts_after_a_pause() {
        let mut f = OneEuro2::new(OneEuroParams::default());
        f.filter(0.0, [0.0, 0.0]);
        f.filter(0.01, [0.0, 0.0]);
        assert_eq!(f.filter(2.0, [800.0, 400.0]), [800.0, 400.0]);
    }
}
