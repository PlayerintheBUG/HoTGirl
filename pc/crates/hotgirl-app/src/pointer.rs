//! Moving the real mouse pointer with the head, on every calibrated monitor.
//!
//! - Output: a virtual absolute pointer made with uinput. On KDE Plasma 6
//!   (KWin) its range is mapped 1:1 onto the bounding box of the desktop in
//!   logical pixels, so no portal dialog is needed (checked on Plasma 6.8).
//! - Monitors: read from `kscreen-doctor -o` (name, logical position and
//!   size). Each monitor has its own calibration; all calibrations share one
//!   head frame (only the first one recenters) and one re-anchoring
//!   correction.
//! - Global hotkeys and "the real mouse moved" are read directly from the
//!   keyboards and mice in /dev/input (the user is in the `input` group), so
//!   they work whatever window has the focus.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::persist::NodAction;
use evdev::{
    uinput::VirtualDevice, AbsInfo, AbsoluteAxisCode, AttributeSet, Device, EventSummary,
    EventType, InputEvent, KeyCode, RelativeAxisCode, UinputAbsSetup,
};
use hotgirl_core::calib::{self, pose_rotation, Calibration};
use hotgirl_core::filter::{OneEuro2, OneEuroParams};
use hotgirl_core::flick::{FlickDetector, FlickOutput, FlickParams};
use hotgirl_core::learn::{self, LearnParams};
use hotgirl_core::Pose;
use nalgebra::{Rotation3, Vector3};

use crate::hotkeys::{self, Action, Binding, Mods};
use crate::i18n::tr;
use crate::AppState;

/// Name of our virtual device, so that it is not taken for a real mouse.
const DEVICE_NAME: &str = "HoTGirl head pointer";
/// A point this far outside the current monitor (logical px) still counts as
/// on it, so the pointer does not flicker between monitors at the seam.
const HYSTERESIS_PX: f64 = 40.0;
/// Re-anchoring from the hotkey: wait, then average the pose.
const ANCHOR_SETTLE: Duration = Duration::from_millis(400);
const ANCHOR_AVERAGE: Duration = Duration::from_millis(600);
/// A click counts as the end of a correction with the real mouse only this
/// soon after the mouse started moving.
const LEARN_WINDOW: Duration = Duration::from_secs(6);

/// A monitor in desktop logical coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Monitor {
    /// Short Italian description, with its side when there are several.
    pub fn label(&self, all: &[Monitor]) -> String {
        let side = if all.len() < 2 {
            String::new()
        } else {
            let min_x = all.iter().map(|m| m.x).fold(f64::INFINITY, f64::min);
            let max_x = all.iter().map(|m| m.x).fold(f64::NEG_INFINITY, f64::max);
            if self.x == min_x {
                format!(" – {}", tr("sinistra", "left"))
            } else if self.x == max_x {
                format!(" – {}", tr("destra", "right"))
            } else {
                format!(" – {}", tr("centro", "center"))
            }
        };
        format!("{} {}×{}{}", self.name, self.w, self.h, side)
    }
}

/// One calibrated monitor.
#[derive(Debug, Clone)]
pub struct MonitorCal {
    pub monitor: Monitor,
    pub calibration: Calibration,
    /// Leave-one-out RMS angle, for display.
    pub rms_deg: f64,
}

/// What the pointer thread and the UI share.
pub struct PointerState {
    pub monitors: Vec<Monitor>,
    pub cals: Vec<MonitorCal>,
    /// Re-anchoring correction, applied on the left of the measured rotation.
    pub correction: Rotation3<f64>,
    /// Corrected head rotation while pointing at the sticker, and the nose
    /// direction used for it.
    pub anchor: Option<(Rotation3<f64>, Vector3<f64>)>,
    pub status: String,
    pub last_message: String,
    /// Index into `cals` of the monitor the pointer is on.
    pub current: Option<usize>,
    /// Last pointer position sent, desktop coordinates.
    pub last_point: Option<[f64; 2]>,
    /// Cursor spread in px over the last half second: (raw, filtered).
    pub jitter: Option<(f64, f64)>,
    /// Corrections learned from the real mouse since the start, and the
    /// error of the last one in degrees.
    pub learned: (u32, f64),
}

impl Default for PointerState {
    fn default() -> Self {
        Self {
            monitors: detect_monitors(),
            cals: Vec::new(),
            correction: Rotation3::identity(),
            anchor: None,
            status: String::new(),
            last_message: String::new(),
            current: None,
            last_point: None,
            jitter: None,
            learned: (0, 0.0),
        }
    }
}

impl PointerState {
    /// Forgets every calibration: needed whenever the head frame changes.
    pub fn clear_calibrations(&mut self) {
        self.cals.clear();
        self.correction = Rotation3::identity();
        self.anchor = None;
        self.current = None;
    }

    /// Stores (or replaces) the calibration of a monitor.
    pub fn set_calibration(&mut self, cal: MonitorCal) {
        self.cals.retain(|c| c.monitor.name != cal.monitor.name);
        self.cals.push(cal);
        self.current = None;
    }

    /// Learns from a click at `cursor` (desktop coordinates) made while the
    /// measured head rotation was `measured`: moves the correction by `rate`
    /// of the error. Returns the error in degrees, or `None` when the click
    /// is not on a calibrated monitor or too far to be a correction.
    pub fn learn(&mut self, measured: &Rotation3<f64>, cursor: [f64; 2], rate: f64) -> Option<f64> {
        let cal = self.cals.iter().find(|c| {
            let m = &c.monitor;
            cursor[0] >= m.x && cursor[0] < m.x + m.w && cursor[1] >= m.y && cursor[1] < m.y + m.h
        })?;
        let local = [cursor[0] - cal.monitor.x, cursor[1] - cal.monitor.y];
        let params = LearnParams {
            rate,
            ..LearnParams::default()
        };
        let lesson = learn::lesson(
            &cal.calibration,
            &(self.correction * measured),
            local,
            &params,
        )?;
        self.correction = lesson.step * self.correction;
        Some(lesson.error_deg)
    }

    pub fn corrected(&self, pose: &Pose) -> Rotation3<f64> {
        self.correction * pose_rotation(pose)
    }

    /// Re-anchors on the sticker with a measured (uncorrected) pose. Returns
    /// how far the pointer moved, in degrees.
    pub fn reanchor(&mut self, pose: &Pose) -> Option<f64> {
        let (anchor, nose) = self.anchor?;
        let measured = pose_rotation(pose);
        let old = self.correction;
        self.correction = calib::reanchor_correction(&nose, &measured, &anchor);
        Some(
            ((old * measured) * nose)
                .angle(&((self.correction * measured) * nose))
                .to_degrees(),
        )
    }
}

/// Shared flags the input threads update.
#[derive(Default)]
pub struct PointerFlags {
    /// Head control of the mouse is on.
    pub enabled: AtomicBool,
    /// Incremented on each movement of a real mouse.
    pub mouse_motion: AtomicU64,
    /// Incremented on each click, real or from a click key.
    pub clicks: AtomicU64,
    /// Click keys held down: left and right button.
    pub left_held: AtomicBool,
    pub right_held: AtomicBool,
    /// Set by the re-anchor hotkey, cleared by the pointer thread.
    pub reanchor_request: AtomicBool,
    /// Set by the "record sticker" hotkey, cleared by the pointer thread.
    pub sticker_request: AtomicBool,
    /// Configuration or calibrations changed: save them.
    pub dirty: AtomicBool,
    /// The full-screen calibration is open: the pointer stays still.
    pub calibrating: AtomicBool,
    pub keyboards: AtomicU64,
    pub mice: AtomicU64,
}

/// Reads the monitors from `kscreen-doctor -o`. Empty when unavailable.
pub fn detect_monitors() -> Vec<Monitor> {
    let Ok(out) = Command::new("kscreen-doctor").arg("-o").output() else {
        return Vec::new();
    };
    let mut monitors = parse_kscreen(&String::from_utf8_lossy(&out.stdout));
    monitors.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    monitors
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip "[...letter".
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse_kscreen(text: &str) -> Vec<Monitor> {
    let text = strip_ansi(text);
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    let mut enabled = false;
    let mut flush = |name: &mut Option<String>, enabled: bool, geo: Option<[f64; 4]>| {
        if let (Some(n), true, Some(g)) = (name.take(), enabled, geo) {
            out.push(Monitor {
                name: n,
                x: g[0],
                y: g[1],
                w: g[2],
                h: g[3],
            });
        }
    };
    let mut geo: Option<[f64; 4]> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Output:") {
            flush(&mut name, enabled, geo.take());
            enabled = false;
            name = rest.split_whitespace().nth(1).map(str::to_string);
        } else if t == "enabled" {
            enabled = true;
        } else if t == "disabled" {
            enabled = false;
        } else if let Some(rest) = t.strip_prefix("Geometry:") {
            // "2048,0 2048x1152"
            let mut parts = rest.split_whitespace();
            let pos = parts.next().unwrap_or("");
            let size = parts.next().unwrap_or("");
            let p: Vec<f64> = pos.split(',').filter_map(|v| v.parse().ok()).collect();
            let s: Vec<f64> = size.split('x').filter_map(|v| v.parse().ok()).collect();
            if p.len() == 2 && s.len() == 2 {
                geo = Some([p[0], p[1], s[0], s[1]]);
            }
        }
    }
    flush(&mut name, enabled, geo.take());
    out
}

/// Picks the monitor the nose points at and returns its index and the
/// point in desktop coordinates. Stays on `current` while the point is
/// within [`HYSTERESIS_PX`] of it; otherwise takes a monitor that contains
/// the point, or else the one with the nearest edge, clamping to it.
pub fn choose_point(
    cals: &[MonitorCal],
    rot: &Rotation3<f64>,
    current: Option<usize>,
) -> Option<(usize, [f64; 2])> {
    let projected: Vec<Option<[f64; 2]>> = cals
        .iter()
        .map(|c| {
            c.calibration
                .project_rot(rot)
                .filter(|p| p[0].is_finite() && p[1].is_finite())
        })
        .collect();
    // Distance outside the monitor (0 when inside).
    let outside = |i: usize| -> Option<f64> {
        let p = projected[i]?;
        let m = &cals[i].monitor;
        let dx = (-p[0]).max(p[0] - m.w).max(0.0);
        let dy = (-p[1]).max(p[1] - m.h).max(0.0);
        Some(dx.hypot(dy))
    };
    let chosen = current
        .filter(|&i| i < cals.len() && outside(i).is_some_and(|d| d <= HYSTERESIS_PX))
        .or_else(|| (0..cals.len()).find(|&i| outside(i) == Some(0.0)))
        .or_else(|| {
            (0..cals.len())
                .filter_map(|i| outside(i).map(|d| (i, d)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        })?;
    let p = projected[chosen]?;
    let m = &cals[chosen].monitor;
    Some((
        chosen,
        [
            m.x + p[0].clamp(0.0, m.w - 1.0),
            m.y + p[1].clamp(0.0, m.h - 1.0),
        ],
    ))
}

/// Bounding box of all monitors: (x, y, w, h).
fn desktop_box(monitors: &[Monitor]) -> Option<(f64, f64, f64, f64)> {
    if monitors.is_empty() {
        return None;
    }
    let x0 = monitors.iter().map(|m| m.x).fold(f64::INFINITY, f64::min);
    let y0 = monitors.iter().map(|m| m.y).fold(f64::INFINITY, f64::min);
    let x1 = monitors
        .iter()
        .map(|m| m.x + m.w)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = monitors
        .iter()
        .map(|m| m.y + m.h)
        .fold(f64::NEG_INFINITY, f64::max);
    Some((x0, y0, x1 - x0, y1 - y0))
}

fn make_device(w: i32, h: i32) -> std::io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    keys.insert(KeyCode::BTN_LEFT);
    keys.insert(KeyCode::BTN_RIGHT);
    let ax = UinputAbsSetup::new(AbsoluteAxisCode::ABS_X, AbsInfo::new(0, 0, w - 1, 0, 0, 0));
    let ay = UinputAbsSetup::new(AbsoluteAxisCode::ABS_Y, AbsInfo::new(0, 0, h - 1, 0, 0, 0));
    VirtualDevice::builder()?
        .name(DEVICE_NAME)
        .with_keys(&keys)?
        .with_absolute_axis(&ax)?
        .with_absolute_axis(&ay)?
        .build()
}

/// Starts the input reader threads and the pointer thread.
pub fn start(state: Arc<AppState>) {
    start_input_threads(Arc::clone(&state));
    let flags = &state.pointer_flags;
    let monitors = state.pointer.lock().unwrap().monitors.clone();
    eprintln!(
        "mouse: {} monitor ({}), tasti globali da {} tastiere, pausa da {} mouse",
        monitors.len(),
        monitors
            .iter()
            .map(|m| format!("{} {}x{}+{}+{}", m.name, m.w, m.h, m.x, m.y))
            .collect::<Vec<_>>()
            .join(", "),
        flags.keyboards.load(Ordering::Relaxed),
        flags.mice.load(Ordering::Relaxed)
    );
    thread::spawn(move || pointer_loop(state));
}

fn start_input_threads(state: Arc<AppState>) {
    for (_path, dev) in evdev::enumerate() {
        if dev.name() == Some(DEVICE_NAME) {
            continue;
        }
        let is_keyboard = dev.supported_keys().is_some_and(|k| {
            k.contains(KeyCode::KEY_SPACE)
                && k.contains(KeyCode::KEY_LEFTCTRL)
                && k.contains(KeyCode::KEY_A)
        });
        let is_mouse = dev
            .supported_relative_axes()
            .is_some_and(|r| r.contains(RelativeAxisCode::REL_X));
        if !is_keyboard && !is_mouse {
            continue;
        }
        let flags = &state.pointer_flags;
        if is_keyboard {
            flags.keyboards.fetch_add(1, Ordering::Relaxed);
        }
        if is_mouse {
            flags.mice.fetch_add(1, Ordering::Relaxed);
        }
        let st = Arc::clone(&state);
        thread::spawn(move || input_loop(dev, st));
    }
}

fn input_loop(mut dev: Device, state: Arc<AppState>) {
    let flags = &state.pointer_flags;
    // Left and right of each modifier.
    let (mut ctrl, mut alt, mut shift, mut meta) = ([false; 2], [false; 2], [false; 2], [false; 2]);
    // The click key held on this keyboard, and its action.
    let mut held: Option<(String, Action)> = None;
    loop {
        let events = match dev.fetch_events() {
            Ok(e) => e,
            Err(_) => return, // unplugged
        };
        for ev in events {
            match ev.destructure() {
                EventSummary::RelativeAxis(_, _, v) if v != 0 => {
                    flags.mouse_motion.fetch_add(1, Ordering::Relaxed);
                }
                EventSummary::Key(_, code, value) => {
                    let down = value != 0;
                    match code {
                        KeyCode::KEY_LEFTCTRL => ctrl[0] = down,
                        KeyCode::KEY_RIGHTCTRL => ctrl[1] = down,
                        KeyCode::KEY_LEFTALT => alt[0] = down,
                        KeyCode::KEY_RIGHTALT => alt[1] = down,
                        KeyCode::KEY_LEFTSHIFT => shift[0] = down,
                        KeyCode::KEY_RIGHTSHIFT => shift[1] = down,
                        KeyCode::KEY_LEFTMETA => meta[0] = down,
                        KeyCode::KEY_RIGHTMETA => meta[1] = down,
                        _ => {}
                    }
                    if value == 1 && (code == KeyCode::BTN_LEFT || code == KeyCode::BTN_RIGHT) {
                        flags.clicks.fetch_add(1, Ordering::Relaxed);
                    }
                    let name = format!("{code:?}");
                    if value == 0 {
                        if held.as_ref().is_some_and(|h| h.0 == name) {
                            let (_, action) = held.take().unwrap();
                            set_held(flags, action, false);
                        }
                        continue;
                    }
                    if value != 1 {
                        continue; // only presses, not repeats
                    }
                    if hotkeys::is_modifier(&name) || name.starts_with("BTN_") {
                        continue;
                    }
                    let mods = Mods {
                        ctrl: ctrl[0] || ctrl[1],
                        alt: alt[0] || alt[1],
                        shift: shift[0] || shift[1],
                        meta: meta[0] || meta[1],
                    };
                    if let Some(action) = on_key(&state, mods, &name) {
                        if action.is_held() {
                            held = Some((name, action));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn set_held(flags: &PointerFlags, action: Action, down: bool) {
    let flag = match action {
        Action::LeftClick => &flags.left_held,
        Action::RightClick => &flags.right_held,
        _ => return,
    };
    flag.store(down, Ordering::Release);
    if down {
        flags.clicks.fetch_add(1, Ordering::Relaxed);
    }
}

/// A key press anywhere: records a new binding, or runs the bound action
/// and returns it.
fn on_key(state: &AppState, mods: Mods, key: &str) -> Option<Action> {
    let capturing = state.hotkey_capture.lock().unwrap().take();
    if let Some(action) = capturing {
        if key == "KEY_ESC" {
            return None; // cancelled
        }
        let binding = Binding::new(mods, key);
        let mut cfg = state.config.lock().unwrap();
        for e in cfg.hotkeys.iter_mut() {
            e.bindings.retain(|b| *b != binding);
        }
        if let Some(e) = cfg.hotkeys.iter_mut().find(|e| e.action == action) {
            e.bindings.push(binding);
        }
        drop(cfg);
        state.pointer_flags.dirty.store(true, Ordering::Release);
        return None;
    }
    let action = hotkeys::lookup(&state.config.lock().unwrap().hotkeys, mods, key)?;
    run_action(state, action);
    Some(action)
}

/// Runs an action, from a hotkey or from a button.
pub fn run_action(state: &AppState, action: Action) {
    let flags = &state.pointer_flags;
    match action {
        Action::ToggleMouse => toggle(state),
        Action::LeftClick | Action::RightClick => set_held(flags, action, true),
        Action::ToggleNod => {
            let mut cfg = state.config.lock().unwrap();
            cfg.nod_click = !cfg.nod_click;
            let on = cfg.nod_click;
            drop(cfg);
            state.pointer.lock().unwrap().last_message = if on {
                tr("Clic col cenno attivo", "Flick click on")
            } else {
                tr("Clic col cenno spento", "Flick click off")
            }
            .into();
            flags.dirty.store(true, Ordering::Release);
        }
        Action::Reanchor => flags.reanchor_request.store(true, Ordering::Release),
        Action::SetSticker => flags.sticker_request.store(true, Ordering::Release),
        Action::ToggleFilter => {
            let mut cfg = state.config.lock().unwrap();
            cfg.filter_enabled = !cfg.filter_enabled;
            let on = cfg.filter_enabled;
            drop(cfg);
            state.pointer.lock().unwrap().last_message = if on {
                tr("Filtro anti-tremolio attivo", "Anti-jitter filter on")
            } else {
                tr("Filtro anti-tremolio spento", "Anti-jitter filter off")
            }
            .into();
            flags.dirty.store(true, Ordering::Release);
        }
        Action::Recenter => {
            state.recenter();
            state.pointer.lock().unwrap().last_message = tr(
                "Ricentrato: calibrazioni cancellate, vanno rifatte",
                "Recentered: calibrations cleared, redo them",
            )
            .into();
            flags.dirty.store(true, Ordering::Release);
        }
    }
}

fn toggle(state: &AppState) {
    let on = !state.pointer_flags.enabled.load(Ordering::Acquire);
    state.pointer_flags.enabled.store(on, Ordering::Release);
}

#[derive(Clone, Copy, PartialEq)]
enum AnchorPurpose {
    Reanchor,
    SetSticker,
}

struct AnchorCapture {
    purpose: AnchorPurpose,
    start: Instant,
    last_version: u64,
    samples: Vec<Pose>,
}

fn pointer_loop(state: Arc<AppState>) {
    let flags = &state.pointer_flags;
    let mut device: Option<(VirtualDevice, (f64, f64, f64, f64))> = None;
    let mut filter = OneEuro2::new(OneEuroParams::default());
    let mut last_version = 0u64;
    let mut last_motion = flags.mouse_motion.load(Ordering::Relaxed);
    let mut paused_ray: Option<Vector3<f64>> = None;
    let mut anchor_capture: Option<AnchorCapture> = None;
    let epoch = Instant::now();
    let mut was_enabled = false;
    let mut jitter = JitterMeter::default();
    // Buttons as last sent: left, right.
    let mut buttons = [false; 2];
    let mut last_clicks = flags.clicks.load(Ordering::Relaxed);
    // When the current pause for the real mouse started.
    let mut pause_start: Option<Instant> = None;
    let (learn_tx, learn_results) = start_learner();
    let mut nod = FlickDetector::new(FlickParams::default());

    loop {
        thread::sleep(Duration::from_millis(2));

        crate::persist::save_if_dirty(&state);

        // Click keys.
        if let Some((dev, _)) = device.as_mut() {
            for (i, (flag, code)) in [
                (&flags.left_held, KeyCode::BTN_LEFT),
                (&flags.right_held, KeyCode::BTN_RIGHT),
            ]
            .into_iter()
            .enumerate()
            {
                let down = flag.load(Ordering::Acquire);
                if down != buttons[i] && dev.emit(&[button(code, down)]).is_ok() {
                    buttons[i] = down;
                }
            }
        }

        // A click while paused for the real mouse ends a correction: learn
        // from it.
        let clicks = flags.clicks.load(Ordering::Relaxed);
        if clicks != last_clicks {
            last_clicks = clicks;
            let learning = state.config.lock().unwrap().learn_from_mouse;
            if learning && pause_start.is_some_and(|t| t.elapsed() <= LEARN_WINDOW) {
                let measured = pose_rotation(&state.pose.lock().unwrap());
                let _ = learn_tx.send(measured);
            }
        }
        while let Ok((measured, cursor)) = learn_results.try_recv() {
            let rate = state.config.lock().unwrap().learn_rate_pct / 100.0;
            let mut ps = state.pointer.lock().unwrap();
            match cursor {
                Ok(c) => {
                    if let Some(deg) = ps.learn(&measured, c, rate) {
                        ps.learned.0 += 1;
                        ps.learned.1 = deg;
                        flags.dirty.store(true, Ordering::Release);
                    }
                }
                Err(e) => {
                    ps.last_message = crate::trf!(
                        "Impossibile leggere la posizione del cursore: {e}",
                        "Cannot read the cursor position: {e}"
                    )
                }
            }
        }

        // Sticker hotkeys, whether the mouse is on or not.
        for (flag, purpose) in [
            (&flags.reanchor_request, AnchorPurpose::Reanchor),
            (&flags.sticker_request, AnchorPurpose::SetSticker),
        ] {
            if !flag.swap(false, Ordering::AcqRel) {
                continue;
            }
            let mut ps = state.pointer.lock().unwrap();
            let ready = match purpose {
                AnchorPurpose::Reanchor => ps.anchor.is_some(),
                AnchorPurpose::SetSticker => !ps.cals.is_empty(),
            };
            if ready {
                anchor_capture = Some(AnchorCapture {
                    purpose,
                    start: Instant::now(),
                    last_version: state.pose_version.load(Ordering::Acquire),
                    samples: Vec::new(),
                });
                ps.last_message = tr(
                    "Punta l'adesivo e resta fermo…",
                    "Point at the sticker and hold still…",
                )
                .into();
            } else {
                ps.last_message = match purpose {
                    AnchorPurpose::Reanchor => tr(
                        "Riancoraggio impossibile: registra prima l'adesivo",
                        "Cannot re-anchor: record the sticker first",
                    ),
                    AnchorPurpose::SetSticker => tr(
                        "Adesivo: prima calibra almeno un monitor",
                        "Sticker: calibrate a monitor first",
                    ),
                }
                .into();
            }
        }
        if let Some(cap) = anchor_capture.as_mut() {
            let el = cap.start.elapsed();
            if el >= ANCHOR_SETTLE && el < ANCHOR_SETTLE + ANCHOR_AVERAGE {
                let v = state.pose_version.load(Ordering::Acquire);
                if v != cap.last_version {
                    cap.last_version = v;
                    cap.samples.push(*state.pose.lock().unwrap());
                }
            } else if el >= ANCHOR_SETTLE + ANCHOR_AVERAGE {
                let cap = anchor_capture.take().unwrap();
                let mut ps = state.pointer.lock().unwrap();
                match (average_pose(&cap.samples), cap.purpose) {
                    (Some(p), AnchorPurpose::Reanchor) => {
                        let moved = ps.reanchor(&p).unwrap_or(0.0);
                        ps.last_message = crate::trf!(
                            "Riancorato: corretti {moved:.2}°",
                            "Re-anchored: corrected {moved:.2}°"
                        );
                        filter.reset();
                        flags.dirty.store(true, Ordering::Release);
                        state.push_event(hotgirl_protocol::PcEvent::Reanchored);
                    }
                    (Some(p), AnchorPurpose::SetSticker) => {
                        let nose = ps.cals[0].calibration.nose();
                        let r = ps.corrected(&p);
                        ps.anchor = Some((r, nose));
                        ps.last_message = tr("Adesivo registrato", "Sticker recorded").into();
                        flags.dirty.store(true, Ordering::Release);
                        state.push_event(hotgirl_protocol::PcEvent::StickerRecorded);
                    }
                    (None, _) => {
                        ps.last_message = tr(
                            "Adesivo: dati insufficienti (il telefono sta inviando?)",
                            "Sticker: not enough data (is the phone sending?)",
                        )
                        .into()
                    }
                }
            }
        }

        let enabled = flags.enabled.load(Ordering::Acquire);
        if enabled != was_enabled {
            was_enabled = enabled;
            filter.reset();
            jitter = JitterMeter::default();
            state.pointer.lock().unwrap().jitter = None;
            paused_ray = None;
            pause_start = None;
            nod.reset();
        }
        if !enabled {
            state.pointer.lock().unwrap().status = tr("spento", "off").into();
            continue;
        }
        if flags.calibrating.load(Ordering::Acquire) {
            state.pointer.lock().unwrap().status = tr(
                "in pausa durante la calibrazione",
                "paused during calibration",
            )
            .into();
            continue;
        }
        let version = state.pose_version.load(Ordering::Acquire);
        if version == last_version {
            continue;
        }
        last_version = version;
        if state.is_stale(&state.epoch) {
            state.pointer.lock().unwrap().status = tr(
                "in pausa: nessun dato dal telefono",
                "paused: no data from the phone",
            )
            .into();
            continue;
        }

        let pose = *state.pose.lock().unwrap();
        let mut ps = state.pointer.lock().unwrap();
        if ps.cals.is_empty() {
            ps.status = tr("nessun monitor calibrato", "no calibrated monitor").into();
            continue;
        }
        let rot = ps.corrected(&pose);
        let nose = ps.cals[0].calibration.nose();
        let ray = rot * nose;

        // The real mouse takes over until the head turns by RESUME_DEG.
        let motion = flags.mouse_motion.load(Ordering::Relaxed);
        let (pause_on_mouse, resume_deg, filter_on, params, nod_on, nod_cfg) = {
            let cfg = state.config.lock().unwrap();
            (
                cfg.pause_on_mouse,
                cfg.resume_deg,
                cfg.filter_enabled,
                cfg.filter_params(),
                cfg.nod_click,
                cfg.nod.clone(),
            )
        };
        if motion != last_motion {
            last_motion = motion;
            if pause_on_mouse {
                paused_ray = Some(ray);
                pause_start.get_or_insert_with(Instant::now);
                nod.reset();
            }
        }
        if let Some(r0) = paused_ray {
            if ray.angle(&r0).to_degrees() < resume_deg {
                ps.status = tr(
                    "in pausa: stai usando il mouse",
                    "paused: you are using the mouse",
                )
                .into();
                continue;
            }
            paused_ray = None;
            pause_start = None;
            filter.reset();
        }

        let Some((idx, point)) = choose_point(&ps.cals, &rot, ps.current) else {
            ps.status = tr(
                "il naso non punta verso nessun monitor",
                "your nose points at no monitor",
            )
            .into();
            continue;
        };
        ps.current = Some(idx);
        filter.params = params;
        let now = epoch.elapsed().as_secs_f64();
        // A quick flick: the cursor keeps following; if the head comes back,
        // it returns to where the flick started and clicks there.
        let nod_out = if nod_on {
            nod.params = nod_cfg.params();
            let (sx, sy) = screen_signs(&ps.cals[idx].calibration, &rot);
            let az = (-ray.x).atan2(-ray.z).to_degrees();
            let el = (ray.y / ray.norm()).clamp(-1.0, 1.0).asin().to_degrees();
            let out = nod.update(now, az * sx, el * sy, ps.last_point.unwrap_or(point));
            if let Some(e) = nod.event.take() {
                eprintln!("{e}");
                ps.last_message = e;
            }
            out
        } else {
            FlickOutput::Follow
        };
        let filtered = filter.filter(now, point);
        jitter.push(now, point, filtered);
        ps.jitter = jitter.value();
        let (p, nod_click) = match nod_out {
            FlickOutput::Follow => (if filter_on { filtered } else { point }, None),
            FlickOutput::Click { point: h, dir } => (h, Some(nod_cfg.action(dir))),
        };

        // (Re)create the device when the desktop changes.
        let Some(bbox) = desktop_box(&ps.monitors) else {
            ps.status = tr(
                "monitor non rilevati (kscreen-doctor)",
                "monitors not found (kscreen-doctor)",
            )
            .into();
            continue;
        };
        if device.as_ref().map(|d| d.1) != Some(bbox) {
            device = match make_device(bbox.2 as i32, bbox.3 as i32) {
                Ok(d) => Some((d, bbox)),
                Err(e) => {
                    ps.status = crate::trf!(
                        "impossibile creare il mouse virtuale (uinput): {e}",
                        "cannot create the virtual mouse (uinput): {e}",
                    );
                    continue;
                }
            };
        }
        let name = ps.cals[idx].monitor.name.clone();
        drop(ps);
        let (dev, b) = device.as_mut().unwrap();
        let x = (p[0] - b.0).round().clamp(0.0, b.2 - 1.0) as i32;
        let y = (p[1] - b.1).round().clamp(0.0, b.3 - 1.0) as i32;
        let mut res = dev.emit(&[
            InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_X.0, x),
            InputEvent::new(EventType::ABSOLUTE.0, AbsoluteAxisCode::ABS_Y.0, y),
        ]);
        let presses: &[KeyCode] = match nod_click {
            Some(NodAction::Left) => &[KeyCode::BTN_LEFT],
            Some(NodAction::Right) => &[KeyCode::BTN_RIGHT],
            Some(NodAction::Double) => &[KeyCode::BTN_LEFT, KeyCode::BTN_LEFT],
            _ => &[],
        };
        if !presses.is_empty() && !buttons[0] && !buttons[1] {
            for &code in presses {
                res = res
                    .and_then(|_| dev.emit(&[button(code, true)]))
                    .and_then(|_| dev.emit(&[button(code, false)]));
            }
            flags.clicks.fetch_add(1, Ordering::Relaxed);
            last_clicks = flags.clicks.load(Ordering::Relaxed);
        }
        let mut ps = state.pointer.lock().unwrap();
        ps.last_point = Some(p);
        ps.status = match res {
            Ok(()) => crate::trf!("attivo su {name} ({x}, {y})", "on {name} ({x}, {y})"),
            Err(e) => crate::trf!("errore uinput: {e}", "uinput error: {e}"),
        };
    }
}

/// Signs that turn the nose's (azimuth, elevation) into screen-aligned
/// angles: x growing to the right, y growing downward. They come from the
/// calibration, so they hold whatever the phone mount.
fn screen_signs(cal: &Calibration, rot: &Rotation3<f64>) -> (f64, f64) {
    let d = 0.5f64.to_radians();
    let p0 = cal.project_rot(rot);
    let pa = cal.project_rot(&(Rotation3::from_axis_angle(&Vector3::y_axis(), d) * rot));
    let pe = cal.project_rot(&(Rotation3::from_axis_angle(&Vector3::x_axis(), d) * rot));
    let sign = |v: f64, fallback: f64| {
        if v.is_finite() && v != 0.0 {
            v.signum()
        } else {
            fallback
        }
    };
    match (p0, pa, pe) {
        (Some(p0), Some(pa), Some(pe)) => (sign(pa[0] - p0[0], -1.0), sign(pe[1] - p0[1], -1.0)),
        // Azimuth grows to the left, elevation upward.
        _ => (-1.0, -1.0),
    }
}

fn button(code: KeyCode, down: bool) -> InputEvent {
    InputEvent::new(EventType::KEY.0, code.0, down as i32)
}

/// Head rotation measured at a click, and where the cursor turned out to be.
type LearnResult = (Rotation3<f64>, Result<[f64; 2], String>);

/// A thread that asks KWin where the cursor is for each click to learn
/// from, so the pointer loop never waits for it.
fn start_learner() -> (mpsc::Sender<Rotation3<f64>>, mpsc::Receiver<LearnResult>) {
    let (tx, rx) = mpsc::channel::<Rotation3<f64>>();
    let (res_tx, res_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut query: Option<crate::cursor::CursorQuery> = None;
        for measured in rx {
            if query.is_none() {
                match crate::cursor::CursorQuery::new() {
                    Ok(q) => query = Some(q),
                    Err(e) => {
                        let _ = res_tx.send((measured, Err(e)));
                        continue;
                    }
                }
            }
            let r = query.as_mut().unwrap().query(Duration::from_millis(500));
            if r.is_err() {
                query = None; // start again next time
            }
            let _ = res_tx.send((measured, r));
        }
    });
    (tx, res_rx)
}

/// (time s, raw point, filtered point).
type JitterPoint = (f64, [f64; 2], [f64; 2]);

/// Spread of the cursor over the last [`JitterMeter::WINDOW_S`], without and
/// with the filter: with the head still, this is the tremor that reaches
/// the screen.
#[derive(Default)]
struct JitterMeter {
    points: std::collections::VecDeque<JitterPoint>,
}

impl JitterMeter {
    const WINDOW_S: f64 = 0.5;

    fn push(&mut self, t: f64, raw: [f64; 2], filtered: [f64; 2]) {
        self.points.push_back((t, raw, filtered));
        while self
            .points
            .front()
            .is_some_and(|p| t - p.0 > Self::WINDOW_S)
        {
            self.points.pop_front();
        }
    }

    /// RMS distance from the mean, in px: (raw, filtered).
    fn value(&self) -> Option<(f64, f64)> {
        if self.points.len() < 10 {
            return None;
        }
        let spread = |f: &dyn Fn(&JitterPoint) -> [f64; 2]| {
            let n = self.points.len() as f64;
            let (mut mx, mut my) = (0.0, 0.0);
            for p in &self.points {
                let v = f(p);
                mx += v[0] / n;
                my += v[1] / n;
            }
            let ss: f64 = self
                .points
                .iter()
                .map(|p| {
                    let v = f(p);
                    (v[0] - mx).powi(2) + (v[1] - my).powi(2)
                })
                .sum();
            (ss / n).sqrt()
        };
        Some((spread(&|p| p.1), spread(&|p| p.2)))
    }
}

fn average_pose(samples: &[Pose]) -> Option<Pose> {
    if samples.len() < 10 {
        return None;
    }
    let n = samples.len() as f64;
    Some(Pose {
        yaw_deg: samples.iter().map(|p| p.yaw_deg).sum::<f64>() / n,
        pitch_deg: samples.iter().map(|p| p.pitch_deg).sum::<f64>() / n,
        roll_deg: samples.iter().map(|p| p.roll_deg).sum::<f64>() / n,
        ..Pose::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotgirl_core::calib::{Geometry, Model};
    use nalgebra::Matrix3;

    const KSCREEN: &str = "\x1b[01;32mOutput: \x1b[0;0m1 DP-1 905ab6ec\n\tenabled\n\tconnected\n\tpriority 1\n\tGeometry: 2048,0 2048x1152\n\tScale: 1.25\nOutput: 2 HDMI-A-1 f17\n\tenabled\n\tGeometry: 0,0 2048x1152\nOutput: 3 DP-2 abc\n\tdisabled\n\tGeometry: 0,0 1920x1080\n";

    #[test]
    fn parses_kscreen_doctor() {
        let m = parse_kscreen(KSCREEN);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].name, "DP-1");
        assert_eq!(
            (m[0].x, m[0].y, m[0].w, m[0].h),
            (2048.0, 0.0, 2048.0, 1152.0)
        );
        assert_eq!(m[1].name, "HDMI-A-1");
        assert_eq!(desktop_box(&m), Some((0.0, 0.0, 4096.0, 1152.0)));
    }

    /// Monitor whose pixel = 1000·(x/−z, −y/−z) + center + offset: a simple
    /// pinhole projection of the ray, shifted sideways for the second one.
    fn cal(name: &str, x: f64, offset_px: f64) -> MonitorCal {
        let h = Matrix3::new(
            1000.0,
            0.0,
            -(1024.0 + offset_px),
            0.0,
            -1000.0,
            -576.0,
            0.0,
            0.0,
            -1.0,
        );
        MonitorCal {
            monitor: Monitor {
                name: name.into(),
                x,
                y: 0.0,
                w: 2048.0,
                h: 1152.0,
            },
            calibration: Calibration {
                model: Model::A,
                geometry: Geometry::Homography {
                    h,
                    n0: -Vector3::z(),
                },
            },
            rms_deg: 0.0,
        }
    }

    #[test]
    fn picks_the_monitor_looked_at() {
        // Left monitor centered straight ahead, right one 2048 px further.
        let cals = vec![cal("L", 0.0, 0.0), cal("R", 2048.0, -2048.0)];
        let ahead = Rotation3::identity();
        let (i, p) = choose_point(&cals, &ahead, None).unwrap();
        assert_eq!(i, 0);
        assert!(
            (p[0] - 1024.0).abs() < 1e-6 && (p[1] - 576.0).abs() < 1e-6,
            "{p:?}"
        );

        // Turn right by atan(1.5): 1500 px right of the left center, i.e.
        // on the right monitor at desktop x = 2524.
        let right = Rotation3::from_axis_angle(&Vector3::y_axis(), -(1.5f64).atan());
        let (i, p) = choose_point(&cals, &right, None).unwrap();
        assert_eq!(i, 1);
        assert!((p[0] - 2524.0).abs() < 1e-6, "{p:?}");

        // Just past the seam, the current monitor is kept (hysteresis)…
        let seam = Rotation3::from_axis_angle(&Vector3::y_axis(), -(1.044f64).atan());
        assert_eq!(choose_point(&cals, &seam, Some(0)).unwrap().0, 0);
        // …but without a current monitor the right one is chosen.
        assert_eq!(choose_point(&cals, &seam, None).unwrap().0, 1);

        // Far above every monitor: nearest one, clamped to its top edge.
        let up = Rotation3::from_axis_angle(&Vector3::x_axis(), 1.0);
        let (_, p) = choose_point(&cals, &up, Some(0)).unwrap();
        assert_eq!(p[1], 0.0);
    }
}
