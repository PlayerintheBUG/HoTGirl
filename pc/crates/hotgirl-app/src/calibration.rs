//! Full-screen calibration on one monitor, from head orientation only.
//!
//! Flow: the user points the nose at 9 (or 17) targets and presses Space on
//! each (the first, in the center, also recenters). Then the models of
//! [`hotgirl_core::calib`] are fitted and the leave-one-out error is shown.
//! From the result screen the user can test on random targets (T), check
//! the drift by pointing at the center again (D), record the re-anchoring
//! sticker on the bezel (S) and later re-anchor on it (A), which corrects
//! drift and mount slip without recalibrating. The live dot goes through a
//! One Euro filter (F toggles it).

use std::io::{BufWriter, Write};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Stroke};
use hotgirl_core::calib::{self, CalPoint, Report};
use hotgirl_core::filter::{OneEuro2, OneEuroParams};
use hotgirl_core::rotation_to_pose;
use hotgirl_core::Pose;
use nalgebra::Rotation3;

use crate::i18n::tr;
use crate::pointer::{Monitor, MonitorCal};
use crate::AppState;

/// Time between Space and the start of averaging, so the key press and the
/// recenter do not end up in the measurement.
const SETTLE: Duration = Duration::from_millis(300);
/// How long the pose is averaged for each point.
const AVERAGE: Duration = Duration::from_millis(500);
/// Above this spread (degrees) the head was not still: the point is refused.
const MAX_SPREAD_DEG: f64 = 0.6;
/// Fewer pose updates than this in [`AVERAGE`] means the phone is not sending.
const MIN_SAMPLES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Points,
    Result,
    Test,
    Drift,
    /// Recording the sticker's ray.
    SetAnchor,
    /// Pointing at the sticker to correct drift.
    Reanchor,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Points => "calibrazione",
            Phase::Result => "risultato",
            Phase::Test => "test",
            Phase::Drift => "deriva",
            Phase::SetAnchor => "adesivo",
            Phase::Reanchor => "riancoraggio",
        }
    }
}

struct Capture {
    start: Instant,
    last_version: u64,
    samples: Vec<Pose>,
}

struct Measured {
    pose: Pose,
    spread_deg: f64,
    samples: usize,
}

pub struct CalibrationUi {
    pub active: bool,
    /// Monitor diagonal in inches, for converting pixels to millimeters.
    pub diagonal_in: f64,
    /// 4×4 grid plus center (17 points) instead of 3×3.
    pub dense_grid: bool,
    /// Index of the monitor to calibrate in the detected monitors.
    pub monitor: usize,
    /// The monitor being calibrated, fixed at start.
    target_monitor: Option<Monitor>,
    phase: Phase,
    /// Phase to go back to after a re-anchoring.
    return_phase: Phase,
    grid: Vec<[f64; 2]>,
    points: Vec<CalPoint>,
    size: Option<[f64; 2]>,
    capture: Option<Capture>,
    message: String,
    reports: Vec<Report>,
    calibrated_at: Option<Instant>,
    show_live: bool,
    test_target: [f64; 2],
    /// (pixel error, angle error) of each test point.
    test_results: Vec<(f64, f64)>,
    /// (minutes since calibration, pixel error, angle error).
    drift_results: Vec<(f64, f64, f64)>,
    filter_enabled: bool,
    filter: OneEuro2,
    /// Pose version last fed to the filter, and the filtered point.
    filtered: Option<(u64, [f64; 2])>,
    rng: u64,
    log: Option<BufWriter<std::fs::File>>,
    pub log_path: Option<String>,
    started: Instant,
}

impl Default for CalibrationUi {
    fn default() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            | 1;
        Self {
            active: false,
            diagonal_in: 27.0,
            dense_grid: false,
            monitor: 0,
            target_monitor: None,
            phase: Phase::Points,
            return_phase: Phase::Result,
            grid: calib::grid_targets(1.0, 1.0),
            points: Vec::new(),
            size: None,
            capture: None,
            message: String::new(),
            reports: Vec::new(),
            calibrated_at: None,
            show_live: true,
            test_target: [0.5, 0.5],
            test_results: Vec::new(),
            drift_results: Vec::new(),
            filter_enabled: true,
            filter: OneEuro2::new(OneEuroParams::default()),
            filtered: None,
            rng: seed,
            log: None,
            log_path: None,
            started: Instant::now(),
        }
    }
}

impl CalibrationUi {
    /// Enters full screen and starts a new calibration.
    pub fn start(&mut self, ctx: &egui::Context, state: &AppState) {
        self.active = true;
        self.target_monitor = state
            .pointer
            .lock()
            .unwrap()
            .monitors
            .get(self.monitor)
            .cloned();
        {
            let cfg = state.config.lock().unwrap();
            self.diagonal_in = cfg.diagonal_in;
            self.dense_grid = cfg.dense_grid;
        }
        state
            .pointer_flags
            .calibrating
            .store(true, Ordering::Release);
        self.restart();
        if self.log.is_none() {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let path = format!("hotgirl-calib-{secs}.csv");
            match std::fs::File::create(&path) {
                Ok(f) => {
                    let mut w = BufWriter::new(f);
                    let _ = writeln!(
                        w,
                        "phase,t_s,target_x,target_y,screen_w,screen_h,yaw,pitch,roll,spread_deg,samples,err_px,err_deg"
                    );
                    self.log = Some(w);
                    self.log_path = Some(path);
                }
                Err(e) => eprintln!("impossibile creare {path}: {e}"),
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }

    fn restart(&mut self) {
        self.phase = Phase::Points;
        self.grid = if self.dense_grid {
            calib::grid_targets_n(4, 4, 1.0, 1.0)
        } else {
            calib::grid_targets(1.0, 1.0)
        };
        self.filter.reset();
        self.filtered = None;
        self.points.clear();
        self.size = None;
        self.capture = None;
        self.reports.clear();
        self.calibrated_at = None;
        self.test_results.clear();
        self.drift_results.clear();
        self.message.clear();
    }

    fn stop(&mut self, ctx: &egui::Context, state: &AppState) {
        self.active = false;
        state
            .pointer_flags
            .calibrating
            .store(false, Ordering::Release);
        self.capture = None;
        if let Some(w) = self.log.as_mut() {
            let _ = w.flush();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }

    fn next_random(&mut self) -> f64 {
        // xorshift64
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }

    fn new_test_target(&mut self) {
        self.test_target = [
            0.05 + 0.9 * self.next_random(),
            0.05 + 0.9 * self.next_random(),
        ];
    }

    fn mm_per_px(&self, size: [f64; 2]) -> f64 {
        self.diagonal_in * 25.4 / (size[0].hypot(size[1]))
    }

    fn current_target_frac(&self) -> Option<[f64; 2]> {
        match self.phase {
            Phase::Points => self.grid.get(self.points.len()).copied(),
            Phase::Test => Some(self.test_target),
            Phase::Drift => Some([0.5, 0.5]),
            Phase::Result | Phase::SetAnchor | Phase::Reanchor => None,
        }
    }

    /// Measured head rotation with the shared re-anchoring correction.
    fn corrected(state: &AppState, pose: &Pose) -> Rotation3<f64> {
        state.pointer.lock().unwrap().corrected(pose)
    }

    /// Where the nose points now, corrected, raw and filtered.
    fn live_point(&mut self, state: &AppState) -> Option<([f64; 2], [f64; 2])> {
        let best = self.reports.first()?;
        let pose = *state.pose.lock().unwrap();
        let version = state.pose_version.load(Ordering::Acquire);
        let raw = best
            .calibration
            .project_rot(&Self::corrected(state, &pose))?;
        if !raw[0].is_finite() || !raw[1].is_finite() {
            return None;
        }
        let filtered = match self.filtered {
            Some((v, p)) if v == version => p,
            _ => {
                let t = self.started.elapsed().as_secs_f64();
                let p = self.filter.filter(t, raw);
                self.filtered = Some((version, p));
                p
            }
        };
        Some((raw, filtered))
    }

    fn log_row(&mut self, target: [f64; 2], size: [f64; 2], m: &Measured, err: Option<(f64, f64)>) {
        let t = self.started.elapsed().as_secs_f64();
        let phase = self.phase.name();
        if let Some(w) = self.log.as_mut() {
            let (ep, ed) = err.map_or((String::new(), String::new()), |(p, d)| {
                (format!("{p:.2}"), format!("{d:.3}"))
            });
            let _ = writeln!(
                w,
                "{phase},{t:.3},{:.1},{:.1},{:.1},{:.1},{:.4},{:.4},{:.4},{:.3},{},{ep},{ed}",
                target[0],
                target[1],
                size[0],
                size[1],
                m.pose.yaw_deg,
                m.pose.pitch_deg,
                m.pose.roll_deg,
                m.spread_deg,
                m.samples
            );
            let _ = w.flush();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, state: &AppState, stale: bool) {
        let rect = ctx.screen_rect();
        let size = [rect.width() as f64, rect.height() as f64];

        self.handle_keys(ctx, state, size);
        self.advance_capture(state, size);
        let (params, filter_on) = {
            let cfg = state.config.lock().unwrap();
            (cfg.filter_params(), cfg.filter_enabled)
        };
        self.filter.params = params;
        self.filter_enabled = filter_on;
        let live = if self.show_live && !stale {
            self.live_point(state)
        } else {
            None
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(ctx, |ui| {
                let painter = ui.painter();
                let to_screen =
                    |p: [f64; 2]| Pos2::new(rect.min.x + p[0] as f32, rect.min.y + p[1] as f32);

                if let Some(frac) = self.current_target_frac() {
                    let center = to_screen([frac[0] * size[0], frac[1] * size[1]]);
                    let progress = self.capture.as_ref().map(|c| {
                        let el = c.start.elapsed();
                        if el < SETTLE {
                            0.0
                        } else {
                            ((el - SETTLE).as_secs_f32() / AVERAGE.as_secs_f32()).min(1.0)
                        }
                    });
                    draw_target(painter, center, progress);
                }

                if self.phase == Phase::Points {
                    for p in &self.points {
                        painter.circle_filled(to_screen(p.target), 4.0, Color32::DARK_GREEN);
                    }
                }

                if self.phase == Phase::Result {
                    if let Some(best) = self.reports.first() {
                        for h in &best.held_out {
                            let t = to_screen(h.target);
                            painter.circle_stroke(t, 10.0, Stroke::new(2.0_f32, Color32::WHITE));
                            if h.predicted[0].is_finite() && h.predicted[1].is_finite() {
                                let p = to_screen(h.predicted);
                                painter.line_segment(
                                    [t, p],
                                    Stroke::new(2.0_f32, Color32::from_rgb(255, 150, 0)),
                                );
                                painter.circle_filled(p, 5.0, Color32::from_rgb(255, 150, 0));
                            }
                        }
                    }
                }

                // Live dot: where the nose points now. With the filter on,
                // a small gray dot shows the unfiltered point.
                if let Some((raw, filtered)) = live {
                    let shown = if self.filter_enabled { filtered } else { raw };
                    let pos = to_screen(shown);
                    if rect.expand(200.0).contains(pos) {
                        painter.circle_stroke(
                            pos,
                            12.0,
                            Stroke::new(3.0_f32, Color32::from_rgb(0, 220, 255)),
                        );
                    }
                    if self.filter_enabled {
                        painter.circle_filled(to_screen(raw), 3.0, Color32::GRAY);
                    }
                }

                let has_anchor = state.pointer.lock().unwrap().anchor.is_some();
                let text = self.overlay_text(size, stale, has_anchor);
                painter.text(
                    // Between the top row (10 %) and the center row (50 %).
                    Pos2::new(rect.center().x, rect.min.y + 0.17 * rect.height()),
                    Align2::CENTER_TOP,
                    text,
                    FontId::monospace(16.0),
                    Color32::LIGHT_GRAY,
                );
            });

        ctx.request_repaint();
    }

    fn handle_keys(&mut self, ctx: &egui::Context, state: &AppState, size: [f64; 2]) {
        let (esc, space, back, enter, t, d, r, l) = ctx.input(|i| {
            (
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Space),
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::T),
                i.key_pressed(Key::D),
                i.key_pressed(Key::R),
                i.key_pressed(Key::L),
            )
        });
        let (s_key, a_key, f_key) = ctx.input(|i| {
            (
                i.key_pressed(Key::S),
                i.key_pressed(Key::A),
                i.key_pressed(Key::F),
            )
        });
        if f_key {
            crate::pointer::run_action(state, crate::hotkeys::Action::ToggleFilter);
        }
        // A = re-anchor, from the result, test or drift screens.
        if a_key
            && self.capture.is_none()
            && matches!(self.phase, Phase::Result | Phase::Test | Phase::Drift)
        {
            if state.pointer.lock().unwrap().anchor.is_some() {
                self.return_phase = self.phase;
                self.phase = Phase::Reanchor;
                self.message.clear();
            } else {
                self.message = tr(
                    "Prima registra l'adesivo (S)",
                    "Record the sticker first (S)",
                )
                .into();
            }
            return;
        }
        if esc {
            self.stop(ctx, state);
            return;
        }
        if l {
            self.show_live = !self.show_live;
        }
        match self.phase {
            Phase::Points => {
                if back && self.capture.is_none() {
                    self.points.pop();
                    if self.points.is_empty() {
                        self.size = None;
                    }
                    self.message = tr("Ultimo punto annullato", "Last point undone").into();
                }
            }
            Phase::Result => {
                if t {
                    self.phase = Phase::Test;
                    self.new_test_target();
                    self.message.clear();
                } else if d {
                    self.phase = Phase::Drift;
                    self.message.clear();
                } else if r {
                    self.restart();
                } else if s_key {
                    self.phase = Phase::SetAnchor;
                    self.message.clear();
                }
            }
            Phase::Test | Phase::Drift => {
                if enter && self.capture.is_none() {
                    self.phase = Phase::Result;
                    self.message.clear();
                }
            }
            Phase::SetAnchor | Phase::Reanchor => {
                if enter && self.capture.is_none() {
                    self.phase = if self.phase == Phase::Reanchor {
                        self.return_phase
                    } else {
                        Phase::Result
                    };
                    self.message.clear();
                }
            }
        }
        let wants_point = self.current_target_frac().is_some()
            || matches!(self.phase, Phase::SetAnchor | Phase::Reanchor);
        if space && self.capture.is_none() && wants_point {
            if self.phase == Phase::Points {
                if let Some(s) = self.size {
                    if s != size {
                        self.restart();
                        self.message = tr(
                            "La finestra ha cambiato dimensione: calibrazione ricominciata",
                            "The window changed size: calibration restarted",
                        )
                        .into();
                        return;
                    }
                }
                if self.points.is_empty() {
                    // The first calibration defines the reference orientation
                    // with its center point. Further monitors are calibrated
                    // in the same frame, so they must not recenter.
                    let name = self.target_monitor.as_ref().map(|m| m.name.clone());
                    let others = state
                        .pointer
                        .lock()
                        .unwrap()
                        .cals
                        .iter()
                        .any(|c| Some(&c.monitor.name) != name.as_ref());
                    if others {
                        self.message =
                            tr("Altri monitor già calibrati: niente ricentra, si usa il loro riferimento", "Other monitors are already calibrated: no recentering, their reference is used").into();
                    } else {
                        state.recenter();
                    }
                }
            }
            self.capture = Some(Capture {
                start: Instant::now(),
                last_version: state.pose_version.load(Ordering::Acquire),
                samples: Vec::new(),
            });
            self.message.clear();
        }
    }

    fn advance_capture(&mut self, state: &AppState, size: [f64; 2]) {
        let Some(cap) = self.capture.as_mut() else {
            return;
        };
        let el = cap.start.elapsed();
        if el >= SETTLE && el < SETTLE + AVERAGE {
            let v = state.pose_version.load(Ordering::Acquire);
            if v != cap.last_version {
                cap.last_version = v;
                cap.samples.push(*state.pose.lock().unwrap());
            }
            return;
        }
        if el < SETTLE + AVERAGE {
            return;
        }
        let cap = self.capture.take().unwrap();
        let Some(m) = measure(&cap.samples) else {
            self.message = crate::trf!(
                "Pochi dati ({} campioni): il telefono sta inviando?",
                "Too little data ({} samples): is the phone sending?",
                cap.samples.len()
            );
            return;
        };
        if m.spread_deg > MAX_SPREAD_DEG {
            self.message = crate::trf!(
                "Testa non ferma (dispersione {:.2}°): riprova con Spazio",
                "Head not still (spread {:.2}°): try again with Space",
                m.spread_deg
            );
            return;
        }
        if matches!(self.phase, Phase::SetAnchor | Phase::Reanchor) {
            self.finish_anchor(state, &m, size);
            return;
        }
        let frac = self.current_target_frac().unwrap();
        let target = [frac[0] * size[0], frac[1] * size[1]];

        match self.phase {
            Phase::Points => {
                self.size = Some(size);
                // In the shared frame: with the current re-anchoring
                // correction, as every other monitor's calibration.
                let pose = rotation_to_pose(Self::corrected(state, &m.pose).matrix());
                self.points.push(CalPoint { target, pose });
                self.log_row(target, size, &m, None);
                if self.points.len() == self.grid.len() {
                    self.reports = calib::calibrate_best(&self.points, Some(self.mm_per_px(size)));
                    if self.reports.is_empty() {
                        self.message = tr(
                            "Calcolo fallito: ripeti la calibrazione (R)",
                            "Fit failed: redo the calibration (R)",
                        )
                        .into();
                    } else {
                        self.calibrated_at = Some(Instant::now());
                        self.store_calibration(state, size);
                        let summary = self.reports_summary(size);
                        if let Some(w) = self.log.as_mut() {
                            for line in summary.lines() {
                                let _ = writeln!(w, "# {line}");
                            }
                            let _ = w.flush();
                        }
                    }
                    self.phase = Phase::Result;
                }
            }
            Phase::Test | Phase::Drift => {
                let Some(best) = self.reports.first() else {
                    return;
                };
                let c = &best.calibration;
                let rot = Self::corrected(state, &m.pose);
                let px = c.pixel_error_rot(&rot, target).unwrap_or(f64::INFINITY);
                let deg = c.angular_error_rot(&rot, target).unwrap_or(f64::INFINITY);
                self.log_row(target, size, &m, Some((px, deg)));
                if self.phase == Phase::Test {
                    self.test_results.push((px, deg));
                    self.new_test_target();
                } else {
                    let minutes = self
                        .calibrated_at
                        .map_or(0.0, |t| t.elapsed().as_secs_f64() / 60.0);
                    self.drift_results.push((minutes, px, deg));
                }
            }
            Phase::Result | Phase::SetAnchor | Phase::Reanchor => {}
        }
    }

    /// Hands the best calibration to the mouse, for the chosen monitor.
    fn store_calibration(&mut self, state: &AppState, size: [f64; 2]) {
        let Some(best) = self.reports.first() else {
            return;
        };
        let Some(monitor) = self.target_monitor.clone() else {
            self.message = tr(
                "Monitor non rilevato: calibrazione non usabile per il mouse",
                "Monitor not found: calibration not usable for the mouse",
            )
            .into();
            return;
        };
        if (monitor.w - size[0]).abs() > 2.0 || (monitor.h - size[1]).abs() > 2.0 {
            self.message = crate::trf!(
                "ATTENZIONE: la finestra è {}×{} ma {} è {}×{}: forse è sull'altro monitor? Calibrazione non usata per il mouse.",
                "WARNING: the window is {}×{} but {} is {}×{}: is it on the other monitor? Calibration not used for the mouse.",
                size[0], size[1], monitor.name, monitor.w, monitor.h
            );
            return;
        }
        state.pointer.lock().unwrap().set_calibration(MonitorCal {
            monitor: monitor.clone(),
            calibration: best.calibration.clone(),
            rms_deg: best.loo_rms_deg(),
        });
        state.pointer_flags.dirty.store(true, Ordering::Release);
        self.message = crate::trf!(
            "Calibrazione salvata per il mouse su {}",
            "Calibration saved for the mouse on {}",
            monitor.name
        );
    }

    fn finish_anchor(&mut self, state: &AppState, m: &Measured, size: [f64; 2]) {
        let Some(best) = self.reports.first() else {
            self.phase = Phase::Result;
            return;
        };
        let nose = best.calibration.nose();
        let mut ps = state.pointer.lock().unwrap();
        let corrected = ps.corrected(&m.pose);
        // Where the sticker appears on (or off) the screen, for the log.
        let target = best
            .calibration
            .project_rot(&corrected)
            .unwrap_or([f64::NAN, f64::NAN]);
        match self.phase {
            Phase::SetAnchor => {
                ps.anchor = Some((corrected, nose));
                drop(ps);
                state.pointer_flags.dirty.store(true, Ordering::Release);
                state.push_event(hotgirl_protocol::PcEvent::StickerRecorded);
                self.log_row(target, size, m, None);
                self.message =
                    tr("Adesivo registrato. Da ora A (o il tasto rapido globale) = riancora puntando l'adesivo.", "Sticker recorded. From now on A (or the global hotkey) = re-anchor by pointing at the sticker.").into();
                self.phase = Phase::Result;
            }
            Phase::Reanchor => {
                let Some(moved) = ps.reanchor(&m.pose) else {
                    return;
                };
                drop(ps);
                state.pointer_flags.dirty.store(true, Ordering::Release);
                self.filter.reset();
                state.push_event(hotgirl_protocol::PcEvent::Reanchored);
                self.filtered = None;
                self.log_row(target, size, m, Some((f64::NAN, moved)));
                self.message = crate::trf!(
                    "Riancorato: il puntatore si è spostato di {moved:.2}°",
                    "Re-anchored: the pointer moved by {moved:.2}°"
                );
                self.phase = self.return_phase;
            }
            _ => {}
        }
    }

    fn reports_summary(&self, size: [f64; 2]) -> String {
        let mm = self.mm_per_px(size);
        let mut s = String::new();
        for (i, r) in self.reports.iter().enumerate() {
            s.push_str(&crate::trf!(
                "{} modello {}: errore su punti esclusi mediana {:.2}° ({:.0} px, {:.0} mm), RMS {:.2}°, massimo {:.2}° ({:.0} px, {:.0} mm)\n",
                "{} model {}: error on left-out points median {:.2}° ({:.0} px, {:.0} mm), RMS {:.2}°, max {:.2}° ({:.0} px, {:.0} mm)\n",
                if i == 0 { "*" } else { " " },
                r.calibration.model.label(),
                r.loo_median_deg(),
                r.loo_median_px(),
                r.loo_median_px() * mm,
                r.loo_rms_deg(),
                r.loo_max_deg(),
                r.loo_max_px(),
                r.loo_max_px() * mm,
            ));
        }
        s
    }

    fn overlay_text(&self, size: [f64; 2], stale: bool, has_anchor: bool) -> String {
        let mut s = String::new();
        if stale {
            s.push_str(tr(
                "!! NESSUN DATO DAL TELEFONO !!\n\n",
                "!! NO DATA FROM THE PHONE !!\n\n",
            ));
        }
        match self.phase {
            Phase::Points => {
                let n = self.points.len();
                let total = self.grid.len();
                if n == 0 {
                    s.push_str(&crate::trf!("Punto 1/{total} (centro): punta il NASO sul bersaglio, resta fermo e premi Spazio.\nQuesto punto fa anche da ricentra.\n", "Point 1/{total} (center): point your NOSE at the target, hold still and press Space.\nThis point also recenters.\n"));
                } else {
                    s.push_str(&crate::trf!(
                        "Punto {}/{total}: punta il naso sul bersaglio e premi Spazio.\n",
                        "Point {}/{total}: point your nose at the target and press Space.\n",
                        n + 1
                    ));
                }
                s.push_str(tr(
                    "Backspace = annulla ultimo punto   Esc = esci\n",
                    "Backspace = undo last point   Esc = exit\n",
                ));
            }
            Phase::Result => {
                s.push_str(tr("Calibrazione completata.\n", "Calibration complete.\n"));
                s.push_str(&self.reports_summary(size));
                if let Some(best) = self.reports.first() {
                    if let calib::Geometry::Pivot(g) = &best.calibration.geometry {
                        s.push_str(&crate::trf!(
                            "  modello C: distanza occhi-schermo {:.0} mm, occhi rispetto al perno del collo ({:.0}, {:.0}, {:.0}) mm\n",
                            "  model C: eye-screen distance {:.0} mm, eyes relative to the neck pivot ({:.0}, {:.0}, {:.0}) mm\n",
                            g.distance_mm(), g.eye.x, g.eye.y, g.eye.z
                        ));
                    }
                }
                s.push_str(tr("Arancione: errore di ogni punto previsto da un modello che non l'ha visto.\nCerchio azzurro: dove punta il naso ora (punto grigio: senza filtro).\n\n", "Orange: error of each point predicted by a model that did not see it.\nBlue circle: where your nose points now (gray dot: unfiltered).\n\n"));
                if !has_anchor {
                    s.push_str(tr(
                        "S = registra l'adesivo sulla cornice (consigliato subito)\n",
                        "S = record the sticker on the bezel (recommended now)\n",
                    ));
                }
                s.push_str(tr("T = test su punti casuali   D = verifica deriva (centro)   A = riancora sull'adesivo\nR = rifai   L = punto live   F = filtro anti-tremolio   Esc = esci\n", "T = test on random points   D = drift check (center)   A = re-anchor on the sticker\nR = redo   L = live dot   F = anti-jitter filter   Esc = exit\n"));
            }
            Phase::Test => {
                s.push_str(tr("Test: punta il naso sul bersaglio e premi Spazio.   A = riancora   Invio = torna al risultato\n", "Test: point your nose at the target and press Space.   A = re-anchor   Enter = back to the result\n"));
                if !self.test_results.is_empty() {
                    let mm = self.mm_per_px(size);
                    let px: Vec<f64> = self.test_results.iter().map(|r| r.0).collect();
                    let deg: Vec<f64> = self.test_results.iter().map(|r| r.1).collect();
                    let max_px = px.iter().copied().fold(0.0, f64::max);
                    let max_deg = deg.iter().copied().fold(0.0, f64::max);
                    s.push_str(&crate::trf!(
                        "{} punti: mediana {:.2}° ({:.0} px, {:.0} mm), massimo {:.2}° ({:.0} px, {:.0} mm)\n",
                        "{} points: median {:.2}° ({:.0} px, {:.0} mm), max {:.2}° ({:.0} px, {:.0} mm)\n",
                        px.len(),
                        calib::median(deg),
                        calib::median(px.clone()),
                        calib::median(px) * mm,
                        max_deg,
                        max_px,
                        max_px * mm
                    ));
                }
            }
            Phase::Drift => {
                s.push_str(tr("Deriva: punta il naso sul centro e premi Spazio. Ripeti dopo qualche minuto di uso normale.   A = riancora   Invio = torna al risultato\n", "Drift: point your nose at the center and press Space. Repeat after a few minutes of normal use.   A = re-anchor   Enter = back to the result\n"));
                let mm = self.mm_per_px(size);
                for (min, px, deg) in &self.drift_results {
                    s.push_str(&crate::trf!(
                        "  dopo {min:5.1} min: {deg:.2}°  ({px:.0} px, {:.0} mm)\n",
                        "  after {min:5.1} min: {deg:.2}°  ({px:.0} px, {:.0} mm)\n",
                        px * mm
                    ));
                }
            }
            Phase::SetAnchor => {
                s.push_str(tr("ADESIVO: punta il naso sull'adesivo al centro della cornice superiore, resta fermo e premi Spazio.\nQuesta direzione resta il riferimento per riancorare.   Invio = annulla\n", "STICKER: point your nose at the sticker in the middle of the top bezel, hold still and press Space.\nThis direction stays the reference for re-anchoring.   Enter = cancel\n"));
            }
            Phase::Reanchor => {
                s.push_str(tr("RIANCORA: punta il naso sull'adesivo, resta fermo e premi Spazio.   Invio = annulla\n", "RE-ANCHOR: point your nose at the sticker, hold still and press Space.   Enter = cancel\n"));
            }
        }
        s.push_str(if self.filter_enabled {
            tr(
                "\nFiltro anti-tremolio: attivo\n",
                "\nAnti-jitter filter: on\n",
            )
        } else {
            tr(
                "\nFiltro anti-tremolio: spento\n",
                "\nAnti-jitter filter: off\n",
            )
        });
        if !self.message.is_empty() {
            s.push('\n');
            s.push_str(&self.message);
            s.push('\n');
        }
        if let Some(p) = &self.log_path {
            s.push_str(&crate::trf!("\nRegistro: {p}\n", "\nLog: {p}\n"));
        }
        s
    }
}

fn measure(samples: &[Pose]) -> Option<Measured> {
    if samples.len() < MIN_SAMPLES {
        return None;
    }
    let n = samples.len() as f64;
    let mean = |f: fn(&Pose) -> f64| samples.iter().map(f).sum::<f64>() / n;
    let (my, mp, mr) = (
        mean(|p| p.yaw_deg),
        mean(|p| p.pitch_deg),
        mean(|p| p.roll_deg),
    );
    let var = samples
        .iter()
        .map(|p| (p.yaw_deg - my).powi(2) + (p.pitch_deg - mp).powi(2))
        .sum::<f64>()
        / n;
    Some(Measured {
        pose: Pose {
            yaw_deg: my,
            pitch_deg: mp,
            roll_deg: mr,
            ..Pose::default()
        },
        spread_deg: var.sqrt(),
        samples: samples.len(),
    })
}

fn draw_target(painter: &egui::Painter, c: Pos2, progress: Option<f32>) {
    let white = Stroke::new(2.0_f32, Color32::WHITE);
    painter.circle_stroke(c, 18.0, white);
    painter.line_segment(
        [c - egui::vec2(28.0, 0.0), c + egui::vec2(28.0, 0.0)],
        white,
    );
    painter.line_segment(
        [c - egui::vec2(0.0, 28.0), c + egui::vec2(0.0, 28.0)],
        white,
    );
    painter.circle_filled(c, 3.0, Color32::RED);
    if let Some(p) = progress {
        let color = if p <= 0.0 {
            Color32::YELLOW
        } else {
            Color32::GREEN
        };
        let r = Rect::from_center_size(c, egui::vec2(48.0, 48.0));
        painter.rect_stroke(r, 4.0, Stroke::new(2.0 + 3.0 * p, color));
    }
}
