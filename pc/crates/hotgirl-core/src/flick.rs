//! Clicking with a quick nod: the head dips a few degrees and comes back.
//!
//! Up or down both count: the sign of "up" depends on how the phone is
//! mounted, while the calibration hides it from the rest of the program.
//! As soon as a fast vertical movement starts, the cursor is held where it
//! was just before. If the head comes back up within a short time, it was a
//! nod: click at the held point. Anything else (a sideways turn, a slow or a
//! deep movement, one that does not come back) lets the cursor follow again
//! after at most a few samples.

use std::collections::VecDeque;

/// Tunable limits of a nod.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlickParams {
    /// Downward speed that starts a nod, degrees per second.
    pub start_speed_dps: f64,
    /// The head must dip at least this much, degrees…
    pub min_depth_deg: f64,
    /// …and no more than this (looking down at the keyboard is not a nod).
    pub max_depth_deg: f64,
    /// Back within this many degrees of the start, or within
    /// [`Self::return_frac`] of the depth, counts as "came back".
    pub return_deg: f64,
    pub return_frac: f64,
    /// Sideways movement allowed during a nod, degrees.
    pub side_deg: f64,
    /// Longest nod, seconds.
    pub max_duration_s: f64,
}

impl Default for FlickParams {
    fn default() -> Self {
        Self {
            start_speed_dps: 30.0,
            min_depth_deg: 2.0,
            max_depth_deg: 15.0,
            return_deg: 1.5,
            return_frac: 0.4,
            side_deg: 4.0,
            max_duration_s: 0.8,
        }
    }
}

impl FlickParams {
    /// Parameters for a sensitivity 0 (only big, fast nods) … 100 (small,
    /// slower nods).
    pub fn with_sensitivity(sensitivity: f64) -> Self {
        let s = (sensitivity / 100.0).clamp(0.0, 1.0);
        Self {
            start_speed_dps: 50.0 - 35.0 * s,
            min_depth_deg: 3.5 - 2.5 * s,
            ..Self::default()
        }
    }
}

/// What to do with the cursor for this sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FlickOutput {
    /// Move the cursor where the head points.
    Follow,
    /// Keep the cursor at this point.
    Hold([f64; 2]),
    /// Click at this point (the cursor is already there).
    Click([f64; 2]),
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f64,
    az: f64,
    el: f64,
    point: [f64; 2],
}

#[derive(Debug, Clone, Copy)]
enum State {
    Idle,
    Nod {
        start: Sample,
        /// −1 for a nod down, +1 up.
        dir: f64,
        depth: f64,
    },
    /// After a click: keep the point a moment while the head settles.
    AfterClick {
        until: f64,
        point: [f64; 2],
    },
    /// A fast movement that was not a nod: wait until it slows down.
    Moving,
}

/// Detects nods in the stream of head directions.
#[derive(Debug, Clone)]
pub struct FlickDetector {
    pub params: FlickParams,
    history: VecDeque<Sample>,
    state: State,
    /// What just happened, for the log: set on each change of state.
    pub event: Option<String>,
}

impl FlickDetector {
    /// Velocity is measured over at least this time, to tame sensor noise.
    const SPEED_WINDOW_S: f64 = 0.02;
    /// How far back the "before the nod" point may be looked for.
    const LOOKBACK_S: f64 = 0.08;
    const SETTLE_S: f64 = 0.12;

    pub fn new(params: FlickParams) -> Self {
        Self {
            params,
            history: VecDeque::new(),
            state: State::Idle,
            event: None,
        }
    }

    pub fn reset(&mut self) {
        self.history.clear();
        self.state = State::Idle;
    }

    /// Feeds one sample: time (s), azimuth and elevation of the nose (degrees,
    /// elevation positive up) and the point the cursor would go to.
    pub fn update(&mut self, t: f64, az: f64, el: f64, point: [f64; 2]) -> FlickOutput {
        let s = Sample { t, az, el, point };
        self.history.push_back(s);
        while self
            .history
            .front()
            .is_some_and(|h| t - h.t > Self::LOOKBACK_S + Self::SPEED_WINDOW_S)
        {
            self.history.pop_front();
        }
        let (v_az, v_el) = self.speed(t);
        let p = self.params;

        match self.state {
            State::Idle => {
                let vertical = v_el.abs() > p.start_speed_dps && v_az.abs() < 0.6 * v_el.abs();
                if !vertical {
                    return FlickOutput::Follow;
                }
                let dir = v_el.signum();
                // The start is the extreme of the last moments opposite to
                // the movement: where the head was before it dipped.
                let start = self
                    .history
                    .iter()
                    .filter(|h| t - h.t <= Self::LOOKBACK_S)
                    .copied()
                    .min_by(|a, b| (a.el * dir).total_cmp(&(b.el * dir)))
                    .unwrap_or(s);
                self.state = State::Nod {
                    start,
                    dir,
                    depth: (el - start.el) * dir,
                };
                self.event = Some(format!(
                    "cenno: inizio ({:.0}°/s {})",
                    v_el.abs(),
                    if dir < 0.0 { "giù" } else { "su" }
                ));
                FlickOutput::Hold(start.point)
            }
            State::Nod { start, dir, depth } => {
                let now = (el - start.el) * dir;
                let depth = depth.max(now);
                let side = (az - start.az).abs();
                let why = if side > p.side_deg {
                    Some(format!("annullato, di lato {side:.1}°"))
                } else if depth > p.max_depth_deg {
                    Some(format!("annullato, troppo ampio {depth:.1}°"))
                } else if t - start.t > p.max_duration_s {
                    Some(format!(
                        "annullato, non tornato in {:.2} s (ampiezza {depth:.1}°, ora {now:.1}°)",
                        t - start.t
                    ))
                } else {
                    None
                };
                if let Some(why) = why {
                    self.event = Some(format!("cenno: {why}"));
                    self.state = State::Moving;
                    return FlickOutput::Follow;
                }
                let back = now <= p.return_deg.max(p.return_frac * depth);
                if back && depth >= p.min_depth_deg {
                    self.event = Some(format!(
                        "cenno: CLIC (ampiezza {depth:.1}°, {:.2} s)",
                        t - start.t
                    ));
                    self.state = State::AfterClick {
                        until: t + Self::SETTLE_S,
                        point: start.point,
                    };
                    return FlickOutput::Click(start.point);
                }
                if back && now < 0.5 * p.min_depth_deg && t - start.t > 0.15 {
                    self.event = Some(format!("cenno: annullato, troppo piccolo {depth:.1}°"));
                    self.state = State::Idle;
                    return FlickOutput::Follow;
                }
                self.state = State::Nod { start, dir, depth };
                FlickOutput::Hold(start.point)
            }
            State::AfterClick { until, point } => {
                if t < until {
                    FlickOutput::Hold(point)
                } else {
                    self.state = State::Idle;
                    FlickOutput::Follow
                }
            }
            State::Moving => {
                if v_az.hypot(v_el) < 0.5 * p.start_speed_dps {
                    self.state = State::Idle;
                }
                FlickOutput::Follow
            }
        }
    }

    /// (azimuth, elevation) speed in degrees per second.
    fn speed(&self, t: f64) -> (f64, f64) {
        let Some(last) = self.history.back() else {
            return (0.0, 0.0);
        };
        let Some(old) = self
            .history
            .iter()
            .rev()
            .find(|h| t - h.t >= Self::SPEED_WINDOW_S)
        else {
            return (0.0, 0.0);
        };
        let dt = last.t - old.t;
        if dt <= 0.0 {
            return (0.0, 0.0);
        }
        ((last.az - old.az) / dt, (last.el - old.el) / dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 200.0;

    /// Runs a trajectory `f(t) -> (az, el)` for `secs`; the point is the
    /// angles themselves. Returns every output.
    fn run(secs: f64, f: impl Fn(f64) -> (f64, f64)) -> Vec<FlickOutput> {
        let mut d = FlickDetector::new(FlickParams::default());
        let n = (secs / DT) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 * DT;
                let (az, el) = f(t);
                d.update(t, az, el, [az, el])
            })
            .collect()
    }

    fn clicks(out: &[FlickOutput]) -> Vec<[f64; 2]> {
        out.iter()
            .filter_map(|o| match o {
                FlickOutput::Click(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    /// Head still at (10, 0), then a dip of `depth` degrees lasting `dur` s.
    fn nod(depth: f64, dur: f64) -> impl Fn(f64) -> (f64, f64) {
        move |t| {
            let t0 = 0.3;
            let el = if t > t0 && t < t0 + dur {
                -depth * (std::f64::consts::PI * (t - t0) / dur).sin()
            } else {
                0.0
            };
            (10.0, el)
        }
    }

    #[test]
    fn a_quick_nod_clicks_where_the_cursor_was() {
        let out = run(1.0, nod(5.0, 0.25));
        let c = clicks(&out);
        assert_eq!(c.len(), 1, "{out:?}");
        assert!(
            (c[0][0] - 10.0).abs() < 1e-9 && c[0][1].abs() < 0.5,
            "{c:?}"
        );
    }

    #[test]
    fn a_natural_nod_clicks_up_or_down() {
        // 4° in 0.35 s, ending a bit short of the start.
        let down = run(1.5, |t| {
            let (az, el) = nod(4.0, 0.35)(t);
            (az, if t > 0.475 { el - 0.8 } else { el })
        });
        assert_eq!(clicks(&down).len(), 1, "{down:?}");
        let up = run(1.5, |t| {
            let (az, el) = nod(4.0, 0.35)(t);
            (az, -el)
        });
        assert_eq!(clicks(&up).len(), 1);
    }

    #[test]
    fn a_slow_nod_does_not_click() {
        // 5° over 1.5 s: peak speed about 10°/s.
        assert!(clicks(&run(2.5, nod(5.0, 1.5))).is_empty());
    }

    #[test]
    fn looking_down_at_the_keyboard_does_not_click() {
        let out = run(2.0, |t| {
            (
                0.0,
                if t > 0.3 {
                    -30.0 * ((t - 0.3) / 0.3).min(1.0)
                } else {
                    0.0
                },
            )
        });
        assert!(clicks(&out).is_empty());
        // And the cursor follows again once it is clearly not a nod.
        assert_eq!(*out.last().unwrap(), FlickOutput::Follow);
    }

    #[test]
    fn a_fast_sideways_turn_is_never_held() {
        let out = run(1.0, |t| {
            (
                if t > 0.3 {
                    40.0 * ((t - 0.3) / 0.2).min(1.0)
                } else {
                    0.0
                },
                0.0,
            )
        });
        assert!(out.iter().all(|o| *o == FlickOutput::Follow), "{out:?}");
    }

    #[test]
    fn sensitivity_scales_the_limits() {
        let lo = FlickParams::with_sensitivity(0.0);
        let hi = FlickParams::with_sensitivity(100.0);
        assert!(lo.start_speed_dps > hi.start_speed_dps);
        assert!(lo.min_depth_deg > hi.min_depth_deg);
    }
}
