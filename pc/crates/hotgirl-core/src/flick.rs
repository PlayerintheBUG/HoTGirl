//! Clicking with a quick flick of the head: it moves a few degrees in one
//! direction and comes back.
//!
//! The cursor is never held. When a fast movement starts in a direction that
//! has a click assigned, the point where the cursor was is remembered while
//! the cursor keeps following the head. If the head comes back within a
//! short time, it was a flick: the caller puts the cursor back on the
//! remembered point and clicks there. Anything else (a slow or a wide
//! movement, one that drifts sideways or does not come back) is forgotten.
//!
//! Angles are "screen-aligned": `x` grows when the cursor would go right and
//! `y` when it would go down, whatever the phone mount.

use std::collections::VecDeque;

/// Direction of a flick, as seen on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlickDir {
    Down,
    Up,
    Left,
    Right,
}

impl FlickDir {
    pub const ALL: [FlickDir; 4] = [
        FlickDir::Down,
        FlickDir::Up,
        FlickDir::Left,
        FlickDir::Right,
    ];

    pub fn index(self) -> usize {
        self as usize
    }
}

/// Tunable limits of a flick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlickParams {
    /// Speed that starts a flick, degrees per second.
    pub start_speed_dps: f64,
    /// The head must move at least this much, degrees…
    pub min_depth_deg: f64,
    /// …and no more than this (looking at the keyboard is not a flick).
    pub max_depth_deg: f64,
    /// Back within this many degrees of the start, or within
    /// [`Self::return_frac`] of the depth, counts as "came back".
    pub return_deg: f64,
    pub return_frac: f64,
    /// Movement allowed across the flick's direction, degrees.
    pub side_deg: f64,
    /// Longest flick, seconds.
    pub max_duration_s: f64,
    /// Directions that click, by [`FlickDir::index`].
    pub enabled: [bool; 4],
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
            enabled: [true; 4],
        }
    }
}

/// What a sample produced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FlickOutput {
    /// Move the cursor where the head points.
    Follow,
    /// A flick: put the cursor back on `point` and click there.
    Click { point: [f64; 2], dir: FlickDir },
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f64,
    x: f64,
    y: f64,
    point: [f64; 2],
}

impl Sample {
    /// Position along a direction (grows toward it) and across it.
    fn along(&self, dir: FlickDir) -> (f64, f64) {
        match dir {
            FlickDir::Down => (self.y, self.x),
            FlickDir::Up => (-self.y, self.x),
            FlickDir::Right => (self.x, self.y),
            FlickDir::Left => (-self.x, self.y),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    Idle,
    Flick {
        start: Sample,
        dir: FlickDir,
        depth: f64,
    },
    /// A fast movement that was not a flick: wait until it slows down.
    Moving,
}

/// Detects flicks in the stream of head directions.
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
    /// How far back the "before the flick" point may be looked for.
    const LOOKBACK_S: f64 = 0.08;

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

    /// Feeds one sample: time (s), screen-aligned angles of the nose
    /// (degrees) and the point the cursor is at.
    pub fn update(&mut self, t: f64, x: f64, y: f64, point: [f64; 2]) -> FlickOutput {
        let s = Sample { t, x, y, point };
        self.history.push_back(s);
        while self
            .history
            .front()
            .is_some_and(|h| t - h.t > Self::LOOKBACK_S + Self::SPEED_WINDOW_S)
        {
            self.history.pop_front();
        }
        let (vx, vy) = self.speed(t);
        let p = self.params;

        match self.state {
            State::Idle => {
                let horizontal = vx.abs() > vy.abs();
                let (main, cross) = if horizontal { (vx, vy) } else { (vy, vx) };
                if main.abs() <= p.start_speed_dps || cross.abs() >= 0.6 * main.abs() {
                    return FlickOutput::Follow;
                }
                let dir = match (horizontal, main > 0.0) {
                    (true, true) => FlickDir::Right,
                    (true, false) => FlickDir::Left,
                    (false, true) => FlickDir::Down,
                    (false, false) => FlickDir::Up,
                };
                if !p.enabled[dir.index()] {
                    self.state = State::Moving;
                    return FlickOutput::Follow;
                }
                // The start is the point of the last moments farthest back
                // along the movement: where the head was before it left.
                let start = self
                    .history
                    .iter()
                    .filter(|h| t - h.t <= Self::LOOKBACK_S)
                    .copied()
                    .min_by(|a, b| a.along(dir).0.total_cmp(&b.along(dir).0))
                    .unwrap_or(s);
                self.state = State::Flick {
                    start,
                    dir,
                    depth: s.along(dir).0 - start.along(dir).0,
                };
                self.event = Some(format!(
                    "cenno: inizio {} ({:.0}°/s)",
                    dir_name(dir),
                    main.abs()
                ));
                FlickOutput::Follow
            }
            State::Flick { start, dir, depth } => {
                let (a, c) = s.along(dir);
                let (a0, c0) = start.along(dir);
                let now = a - a0;
                let depth = depth.max(now);
                let side = (c - c0).abs();
                let why = if side > p.side_deg {
                    Some(format!("annullato, di traverso {side:.1}°"))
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
                    self.event = Some(format!("cenno {}: {why}", dir_name(dir)));
                    self.state = State::Moving;
                    return FlickOutput::Follow;
                }
                let back = now <= p.return_deg.max(p.return_frac * depth);
                if back && depth >= p.min_depth_deg {
                    self.event = Some(format!(
                        "cenno {}: CLIC (ampiezza {depth:.1}°, {:.2} s)",
                        dir_name(dir),
                        t - start.t
                    ));
                    self.state = State::Idle;
                    self.history.clear();
                    return FlickOutput::Click {
                        point: start.point,
                        dir,
                    };
                }
                if back && t - start.t > 0.15 {
                    self.event = Some(format!(
                        "cenno {}: annullato, troppo piccolo {depth:.1}°",
                        dir_name(dir)
                    ));
                    self.state = State::Idle;
                    return FlickOutput::Follow;
                }
                self.state = State::Flick { start, dir, depth };
                FlickOutput::Follow
            }
            State::Moving => {
                if vx.hypot(vy) < 0.5 * p.start_speed_dps {
                    self.state = State::Idle;
                }
                FlickOutput::Follow
            }
        }
    }

    /// (x, y) speed in degrees per second.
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
        ((last.x - old.x) / dt, (last.y - old.y) / dt)
    }
}

fn dir_name(d: FlickDir) -> &'static str {
    match d {
        FlickDir::Down => "giù",
        FlickDir::Up => "su",
        FlickDir::Left => "sinistra",
        FlickDir::Right => "destra",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 200.0;

    type Trajectory<'a> = dyn Fn(f64) -> (f64, f64) + 'a;

    /// Runs a trajectory `f(t) -> (x, y)` for `secs`; the point is the
    /// angles themselves. Returns every output.
    fn run_with(p: FlickParams, secs: f64, f: impl Fn(f64) -> (f64, f64)) -> Vec<FlickOutput> {
        let mut d = FlickDetector::new(p);
        let n = (secs / DT) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 * DT;
                let (x, y) = f(t);
                d.update(t, x, y, [x, y])
            })
            .collect()
    }

    fn run(secs: f64, f: impl Fn(f64) -> (f64, f64)) -> Vec<FlickOutput> {
        run_with(FlickParams::default(), secs, f)
    }

    fn clicks(out: &[FlickOutput]) -> Vec<([f64; 2], FlickDir)> {
        out.iter()
            .filter_map(|o| match o {
                FlickOutput::Click { point, dir } => Some((*point, *dir)),
                _ => None,
            })
            .collect()
    }

    /// Bump of `depth` degrees lasting `dur` s, starting at 0.3 s.
    fn bump(depth: f64, dur: f64) -> impl Fn(f64) -> f64 {
        move |t| {
            let t0 = 0.3;
            if t > t0 && t < t0 + dur {
                depth * (std::f64::consts::PI * (t - t0) / dur).sin()
            } else {
                0.0
            }
        }
    }

    #[test]
    fn a_quick_nod_down_clicks_where_the_cursor_was() {
        let b = bump(5.0, 0.25);
        let out = run(1.0, |t| (10.0, b(t)));
        let c = clicks(&out);
        assert_eq!(c.len(), 1, "{out:?}");
        assert_eq!(c[0].1, FlickDir::Down);
        assert!(
            (c[0].0[0] - 10.0).abs() < 1e-9 && c[0].0[1].abs() < 0.5,
            "{c:?}"
        );
    }

    #[test]
    fn every_direction_is_recognized() {
        let b = bump(4.0, 0.35);
        let cases: [(FlickDir, Box<Trajectory<'_>>); 4] = [
            (FlickDir::Down, Box::new(|t| (0.0, b(t)))),
            (FlickDir::Up, Box::new(|t| (0.0, -b(t)))),
            (FlickDir::Right, Box::new(|t| (b(t), 0.0))),
            (FlickDir::Left, Box::new(|t| (-b(t), 0.0))),
        ];
        for (dir, f) in cases {
            let c = clicks(&run(1.5, f));
            assert_eq!(c.len(), 1, "{dir:?}");
            assert_eq!(c[0].1, dir);
        }
    }

    #[test]
    fn a_disabled_direction_does_not_click() {
        let b = bump(4.0, 0.35);
        let mut p = FlickParams::default();
        p.enabled[FlickDir::Left.index()] = false;
        assert!(clicks(&run_with(p, 1.5, |t| (-b(t), 0.0))).is_empty());
        assert_eq!(clicks(&run_with(p, 1.5, |t| (b(t), 0.0))).len(), 1);
    }

    #[test]
    fn a_nod_that_stops_short_still_clicks() {
        let b = bump(4.0, 0.35);
        let out = run(1.5, |t| (0.0, if t > 0.475 { b(t) + 0.8 } else { b(t) }));
        assert_eq!(clicks(&out).len(), 1, "{out:?}");
    }

    #[test]
    fn a_slow_nod_does_not_click() {
        // 5° over 1.5 s: peak speed about 10°/s.
        let b = bump(5.0, 1.5);
        assert!(clicks(&run(2.5, |t| (0.0, b(t)))).is_empty());
    }

    #[test]
    fn looking_down_at_the_keyboard_does_not_click() {
        let out = run(2.0, |t| {
            (
                0.0,
                if t > 0.3 {
                    30.0 * ((t - 0.3) / 0.3).min(1.0)
                } else {
                    0.0
                },
            )
        });
        assert!(clicks(&out).is_empty());
    }

    #[test]
    fn turning_to_the_other_monitor_does_not_click() {
        let out = run(1.5, |t| {
            (
                if t > 0.3 {
                    40.0 * ((t - 0.3) / 0.3).min(1.0)
                } else {
                    0.0
                },
                0.0,
            )
        });
        assert!(clicks(&out).is_empty());
    }
}
