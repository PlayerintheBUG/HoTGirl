//! What survives a restart, in `~/.config/hotgirl/`:
//!
//! - `config.json`: hotkeys and options;
//! - `calibrazione.json`: the head frame's center, the monitor calibrations,
//!   the sticker and the re-anchoring correction.
//!
//! Restoring the center keeps every calibration valid while the phone app
//! keeps running. After the phone app restarts, its yaw reference changes:
//! one re-anchoring on the sticker fixes that.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use hotgirl_core::calib::{Calibration, Geometry, Model, PivotGeometry};
use hotgirl_core::ForwardAxis;
use nalgebra::{Matrix3, Quaternion, Rotation3, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use crate::hotkeys::{self, HotkeyEntry};
use crate::pointer::{Monitor, MonitorCal};
use crate::AppState;
use hotgirl_core::flick::{FlickDir, FlickParams};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkeys: Vec<HotkeyEntry>,
    pub filter_enabled: bool,
    /// Anti-jitter strength, 0 (most responsive) … 100 (steadiest). Sets
    /// the filter parameters unless `filter_advanced` is on.
    pub filter_strength: f64,
    /// Use `filter_min_cutoff` and `filter_beta` as they are.
    pub filter_advanced: bool,
    pub filter_min_cutoff: f64,
    pub filter_beta: f64,
    /// Phone sensor rate asked for, in Hz; 0 = the fastest it offers.
    pub sample_rate_hz: u32,
    /// [`crate::theme::THEMES`] id.
    pub theme: String,
    /// "it" or "en".
    pub language: String,
    pub pause_on_mouse: bool,
    /// Head turn (degrees) that ends a pause caused by the real mouse.
    pub resume_deg: f64,
    pub diagonal_in: f64,
    pub dense_grid: bool,
    pub opentrack_addr: String,
    /// Turn the mouse on at start when calibrations were restored.
    pub mouse_on_at_start: bool,
    /// Learn the drift from clicks made after correcting with the real mouse.
    pub learn_from_mouse: bool,
    /// Percentage of the error corrected by each such click.
    pub learn_rate_pct: f64,
    /// Click with a quick flick of the head.
    pub nod_click: bool,
    pub nod: NodSettings,
}

/// What a head flick in one direction does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodAction {
    #[default]
    Nothing,
    Left,
    Right,
    Double,
}

impl NodAction {
    pub const ALL: [NodAction; 4] = [
        NodAction::Nothing,
        NodAction::Left,
        NodAction::Right,
        NodAction::Double,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NodAction::Nothing => crate::i18n::tr("niente", "nothing"),
            NodAction::Left => crate::i18n::tr("clic sinistro", "left click"),
            NodAction::Right => crate::i18n::tr("clic destro", "right click"),
            NodAction::Double => crate::i18n::tr("doppio clic", "double click"),
        }
    }
}

/// Limits of a head flick and what each direction does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodSettings {
    pub start_speed_dps: f64,
    pub min_depth_deg: f64,
    pub max_depth_deg: f64,
    pub max_duration_s: f64,
    /// Back within this percentage of the depth counts as "came back".
    pub return_pct: f64,
    pub side_deg: f64,
    /// Down, up, left, right ([`FlickDir::index`]).
    pub actions: [NodAction; 4],
}

impl Default for NodSettings {
    fn default() -> Self {
        let p = FlickParams::default();
        Self {
            start_speed_dps: p.start_speed_dps,
            min_depth_deg: p.min_depth_deg,
            max_depth_deg: p.max_depth_deg,
            max_duration_s: p.max_duration_s,
            return_pct: p.return_frac * 100.0,
            side_deg: p.side_deg,
            actions: [
                NodAction::Left,
                NodAction::Right,
                NodAction::Nothing,
                NodAction::Nothing,
            ],
        }
    }
}

impl NodSettings {
    pub fn params(&self) -> FlickParams {
        FlickParams {
            start_speed_dps: self.start_speed_dps,
            min_depth_deg: self.min_depth_deg,
            max_depth_deg: self.max_depth_deg.max(self.min_depth_deg + 0.5),
            max_duration_s: self.max_duration_s,
            return_frac: self.return_pct / 100.0,
            side_deg: self.side_deg,
            enabled: self.actions.map(|a| a != NodAction::Nothing),
            ..FlickParams::default()
        }
    }

    pub fn action(&self, dir: FlickDir) -> NodAction {
        self.actions[dir.index()]
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkeys: hotkeys::defaults(),
            filter_enabled: true,
            filter_strength: 50.0,
            filter_advanced: false,
            filter_min_cutoff: 1.0,
            filter_beta: 0.01,
            sample_rate_hz: 0,
            theme: "notte".into(),
            language: "it".into(),
            pause_on_mouse: true,
            resume_deg: 4.0,
            diagonal_in: 27.0,
            dense_grid: false,
            opentrack_addr: "127.0.0.1:4242".into(),
            mouse_on_at_start: false,
            learn_from_mouse: false,
            learn_rate_pct: 20.0,
            nod_click: false,
            nod: NodSettings::default(),
        }
    }
}

impl Config {
    pub fn filter_params(&self) -> hotgirl_core::filter::OneEuroParams {
        let (min_cutoff, beta) = if self.filter_advanced {
            (self.filter_min_cutoff, self.filter_beta)
        } else {
            strength_params(self.filter_strength)
        };
        hotgirl_core::filter::OneEuroParams {
            min_cutoff,
            beta,
            ..Default::default()
        }
    }
}

/// Filter parameters `(min_cutoff Hz, beta)` for a strength 0…100.
///
/// Both move on a log scale: min_cutoff from 4 Hz (barely filtered) to
/// 0.15 Hz (very steady when still), beta from 0.04 to 0.002 (more lag on
/// fast turns as strength grows).
pub fn strength_params(strength: f64) -> (f64, f64) {
    let s = (strength / 100.0).clamp(0.0, 1.0);
    let lerp_log = |a: f64, b: f64| (a.ln() + (b.ln() - a.ln()) * s).exp();
    (lerp_log(4.0, 0.15), lerp_log(0.04, 0.002))
}

/// Named filter strengths shown as buttons.
pub const FILTER_PRESETS: [(&str, &str, f64); 4] = [
    ("Reattivo", "Responsive", 15.0),
    ("Equilibrato", "Balanced", 45.0),
    ("Stabile", "Steady", 70.0),
    ("Molto stabile", "Very steady", 90.0),
];

/// Phone sampling presets: (it, en, Hz, it help, en help). 0 Hz = fastest.
pub const RATE_PRESETS: [(&str, &str, u32, &str, &str); 4] = [
    (
        "Risparmio",
        "Battery saver",
        50,
        "50 Hz: batteria al minimo, cursore un po' più scattoso",
        "50 Hz: least battery, slightly choppier cursor",
    ),
    (
        "Bilanciato",
        "Balanced",
        100,
        "100 Hz: buon compromesso",
        "100 Hz: a good compromise",
    ),
    (
        "Fluido",
        "Smooth",
        200,
        "200 Hz: cursore fluido, più batteria",
        "200 Hz: smooth cursor, more battery",
    ),
    (
        "Massimo",
        "Maximum",
        0,
        "Il massimo del sensore (circa 240 Hz sul Pixel 9a): più batteria e calore",
        "The sensor's maximum (about 240 Hz on the Pixel 9a): most battery and heat",
    ),
];

impl Config {
    /// Applies the language and theme to the whole process.
    pub fn apply_globals(&self) {
        crate::i18n::set_language(&self.language);
        crate::theme::set(&self.theme);
    }
}

fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("hotgirl"))
}

pub fn config_path() -> Option<PathBuf> {
    dir().map(|d| d.join("config.json"))
}

fn state_path() -> Option<PathBuf> {
    dir().map(|d| d.join("calibrazione.json"))
}

pub fn load_config() -> Config {
    let mut cfg: Config = config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    hotkeys::complete(&mut cfg.hotkeys);
    cfg
}

fn write(path: Option<PathBuf>, text: String) -> Result<(), String> {
    let path = path.ok_or("cartella di configurazione sconosciuta")?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // Write then rename, so a crash never leaves half a file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedMonitor {
    name: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SavedGeometry {
    Homography {
        /// Row-major.
        h: [f64; 9],
        n0: [f64; 3],
    },
    Pivot {
        n0: [f64; 3],
        eye: [f64; 3],
        center: [f64; 3],
        ex: [f64; 3],
        ey: [f64; 3],
        ref_px: [f64; 2],
        mm_per_px: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedCal {
    monitor: SavedMonitor,
    model: String,
    rms_deg: f64,
    geometry: SavedGeometry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedState {
    forward: String,
    /// Head frame center, phone quaternion `[x, y, z, w]`.
    reference: Option<[f64; 4]>,
    cals: Vec<SavedCal>,
    /// Sticker: corrected head rotation `[x, y, z, w]` and nose direction.
    anchor: Option<([f64; 4], [f64; 3])>,
    correction: [f64; 4],
}

fn v3(v: &Vector3<f64>) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn to_v3(a: [f64; 3]) -> Vector3<f64> {
    Vector3::new(a[0], a[1], a[2])
}

fn rot_to(r: &Rotation3<f64>) -> [f64; 4] {
    let q = UnitQuaternion::from_rotation_matrix(r);
    [q.i, q.j, q.k, q.w]
}

fn to_rot(a: [f64; 4]) -> Rotation3<f64> {
    UnitQuaternion::from_quaternion(Quaternion::new(a[3], a[0], a[1], a[2])).to_rotation_matrix()
}

fn save_cal(c: &MonitorCal) -> SavedCal {
    let geometry = match &c.calibration.geometry {
        Geometry::Homography { h, n0 } => SavedGeometry::Homography {
            h: [
                h[(0, 0)],
                h[(0, 1)],
                h[(0, 2)],
                h[(1, 0)],
                h[(1, 1)],
                h[(1, 2)],
                h[(2, 0)],
                h[(2, 1)],
                h[(2, 2)],
            ],
            n0: v3(n0),
        },
        Geometry::Pivot(g) => SavedGeometry::Pivot {
            n0: v3(&g.n0),
            eye: v3(&g.eye),
            center: v3(&g.center),
            ex: v3(&g.ex),
            ey: v3(&g.ey),
            ref_px: g.ref_px,
            mm_per_px: g.mm_per_px,
        },
    };
    let m = &c.monitor;
    SavedCal {
        monitor: SavedMonitor {
            name: m.name.clone(),
            x: m.x,
            y: m.y,
            w: m.w,
            h: m.h,
        },
        model: c.calibration.model.id().into(),
        rms_deg: c.rms_deg,
        geometry,
    }
}

fn load_cal(s: SavedCal) -> Option<MonitorCal> {
    let geometry = match s.geometry {
        SavedGeometry::Homography { h, n0 } => Geometry::Homography {
            h: Matrix3::from_row_slice(&h),
            n0: to_v3(n0),
        },
        SavedGeometry::Pivot {
            n0,
            eye,
            center,
            ex,
            ey,
            ref_px,
            mm_per_px,
        } => Geometry::Pivot(PivotGeometry {
            n0: to_v3(n0),
            eye: to_v3(eye),
            center: to_v3(center),
            ex: to_v3(ex),
            ey: to_v3(ey),
            ref_px,
            mm_per_px,
        }),
    };
    Some(MonitorCal {
        monitor: Monitor {
            name: s.monitor.name,
            x: s.monitor.x,
            y: s.monitor.y,
            w: s.monitor.w,
            h: s.monitor.h,
        },
        calibration: Calibration {
            model: Model::from_id(&s.model)?,
            geometry,
        },
        rms_deg: s.rms_deg,
    })
}

/// Saves the configuration and the calibrations.
pub fn save_all(state: &AppState) -> Result<(), String> {
    let cfg = state.config.lock().unwrap().clone();
    write(
        config_path(),
        serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?,
    )?;
    let head = state.head.lock().unwrap().clone();
    let ps = state.pointer.lock().unwrap();
    let saved = SavedState {
        forward: head.forward().id().into(),
        reference: head.reference(),
        cals: ps.cals.iter().map(save_cal).collect(),
        anchor: ps.anchor.map(|(r, n)| (rot_to(&r), v3(&n))),
        correction: rot_to(&ps.correction),
    };
    drop(ps);
    write(
        state_path(),
        serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())?,
    )
}

/// Restores the head frame and the calibrations of the monitors that are
/// still connected with the same geometry. Returns a message for the user.
pub fn restore(state: &AppState) -> Option<String> {
    let text = std::fs::read_to_string(state_path()?).ok()?;
    let saved: SavedState = serde_json::from_str(&text).ok()?;
    let forward = ForwardAxis::from_id(&saved.forward)?;
    let reference = saved.reference?;
    {
        let mut head = state.head.lock().unwrap();
        head.set_forward(forward);
        head.restore_reference(reference);
    }
    let mut ps = state.pointer.lock().unwrap();
    let mut skipped = Vec::new();
    for c in saved.cals {
        let name = c.monitor.name.clone();
        let Some(cal) = load_cal(c) else {
            skipped.push(name);
            continue;
        };
        let same = ps.monitors.contains(&cal.monitor);
        if same {
            ps.cals.push(cal);
        } else {
            skipped.push(name);
        }
    }
    ps.anchor = saved.anchor.map(|(r, n)| (to_rot(r), to_v3(n)));
    ps.correction = to_rot(saved.correction);
    let n = ps.cals.len();
    drop(ps);
    if n == 0 {
        return None;
    }
    let mut msg = crate::trf!(
        "Calibrazioni ripristinate ({n} monitor). Se il cursore è spostato, punta l'adesivo e riancora.",
        "Calibrations restored ({n} monitors). If the cursor is off, point at the sticker and re-anchor.",
    );
    if !skipped.is_empty() {
        let list = skipped.join(", ");
        msg.push_str(&crate::trf!(
            " Scartate perché il monitor è cambiato: {list}.",
            " Dropped because the monitor changed: {list}.",
        ));
    }
    Some(msg)
}

/// Saves if something changed since the last save.
pub fn save_if_dirty(state: &AppState) {
    if state.pointer_flags.dirty.swap(false, Ordering::AcqRel) {
        if let Err(e) = save_all(state) {
            state.pointer.lock().unwrap().last_message =
                crate::trf!("Salvataggio fallito: {e}", "Saving failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_roundtrip() {
        let cal = MonitorCal {
            monitor: Monitor {
                name: "DP-1".into(),
                x: 2048.0,
                y: 0.0,
                w: 2048.0,
                h: 1152.0,
            },
            calibration: Calibration {
                model: Model::B,
                geometry: Geometry::Homography {
                    h: Matrix3::new(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 1.0),
                    n0: Vector3::new(0.1, -0.2, -0.97),
                },
            },
            rms_deg: 2.5,
        };
        let json = serde_json::to_string(&save_cal(&cal)).unwrap();
        let back = load_cal(serde_json::from_str(&json).unwrap()).unwrap();
        assert_eq!(back.calibration, cal.calibration);
        assert_eq!(back.monitor, cal.monitor);

        let r = Rotation3::from_euler_angles(0.1, 0.2, -0.3);
        assert!((to_rot(rot_to(&r)).matrix() - r.matrix()).abs().max() < 1e-12);
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let cfg = Config::default();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hotkeys, cfg.hotkeys);
        // Missing fields take their default.
        let (c0, b0) = strength_params(0.0);
        let (c1, b1) = strength_params(100.0);
        assert!((c0 - 4.0).abs() < 1e-9 && (c1 - 0.15).abs() < 1e-9);
        assert!(b0 > b1 && strength_params(50.0).0 < c0);
        let partial: Config = serde_json::from_str("{\"filter_beta\": 0.02}").unwrap();
        assert_eq!(partial.filter_beta, 0.02);
        assert!(partial.pause_on_mouse);
    }
}
