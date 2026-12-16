//! Learning the drift from the corrections made with the real mouse.
//!
//! When the head puts the cursor near a target and the hand finishes the job
//! with the real mouse, the distance between where the head pointed and where
//! the click happened is the tracking error at that moment. Each such click
//! moves the correction a small step toward removing it, so slow drift and a
//! phone that slipped are absorbed without any explicit action.

use nalgebra::{Matrix2, Rotation3, Vector2, Vector3};

use crate::calib::Calibration;

/// How strongly one click corrects, and which clicks are believed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LearnParams {
    /// Fraction of the measured error corrected by one click, 0…1.
    pub rate: f64,
    /// Clicks farther than this from where the head pointed (degrees) are
    /// ignored: the mouse was used for something else.
    pub max_deg: f64,
}

impl Default for LearnParams {
    fn default() -> Self {
        Self {
            rate: 0.2,
            max_deg: 5.0,
        }
    }
}

/// Rotation by `yaw` around the vertical axis and `pitch` around the
/// horizontal one (radians), in the opentrack world frame.
pub fn yaw_pitch(yaw: f64, pitch: f64) -> Rotation3<f64> {
    Rotation3::from_axis_angle(&Vector3::y_axis(), yaw)
        * Rotation3::from_axis_angle(&Vector3::x_axis(), pitch)
}

/// The yaw and pitch (radians) of the rotation `Q` that, applied on the
/// left of the head rotation `r`, makes `cal` project it exactly onto
/// `target` (pixels of that monitor). `None` when there is no such small
/// rotation.
pub fn offset_toward(
    cal: &Calibration,
    r: &Rotation3<f64>,
    target: [f64; 2],
) -> Option<(f64, f64)> {
    let proj = |x: &Vector2<f64>| -> Option<Vector2<f64>> {
        let p = cal.project_rot(&(yaw_pitch(x[0], x[1]) * r))?;
        (p[0].is_finite() && p[1].is_finite()).then(|| Vector2::new(p[0], p[1]))
    };
    let t = Vector2::new(target[0], target[1]);
    let h = 1e-5;
    let mut x = Vector2::zeros();
    for _ in 0..20 {
        let p = proj(&x)?;
        let e = t - p;
        if e.norm() < 1e-3 {
            return Some((x[0], x[1]));
        }
        let pa = proj(&(x + Vector2::new(h, 0.0)))?;
        let pb = proj(&(x + Vector2::new(0.0, h)))?;
        let j = Matrix2::from_columns(&[(pa - p) / h, (pb - p) / h]);
        x += j.try_inverse()? * e;
        if !x.iter().all(|v| v.is_finite()) || x.norm() > 0.6 {
            return None;
        }
    }
    ((t - proj(&x)?).norm() < 0.5).then(|| (x[0], x[1]))
}

/// What one click teaches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lesson {
    /// Error measured at the click, degrees.
    pub error_deg: f64,
    /// Rotation to apply on the left of the current correction.
    pub step: Rotation3<f64>,
}

/// The step to take for a click at `target` while the (corrected) head
/// rotation was `r`. `None` when the click is too far to be a correction.
pub fn lesson(
    cal: &Calibration,
    r: &Rotation3<f64>,
    target: [f64; 2],
    params: &LearnParams,
) -> Option<Lesson> {
    let (yaw, pitch) = offset_toward(cal, r, target)?;
    let error_deg = yaw.hypot(pitch).to_degrees();
    if error_deg > params.max_deg {
        return None;
    }
    let k = params.rate.clamp(0.0, 1.0);
    Some(Lesson {
        error_deg,
        step: yaw_pitch(k * yaw, k * pitch),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calib::{Geometry, Model};
    use nalgebra::Matrix3;

    /// Pinhole monitor: pixel = 1000·(x/−z, −y/−z) + (1024, 576).
    fn cal() -> Calibration {
        Calibration {
            model: Model::A,
            geometry: Geometry::Homography {
                h: Matrix3::new(1000.0, 0.0, -1024.0, 0.0, -1000.0, -576.0, 0.0, 0.0, -1.0),
                n0: -Vector3::z(),
            },
        }
    }

    #[test]
    fn finds_the_offset_of_a_drifted_yaw() {
        let c = cal();
        // The head really points at the center, but the yaw drifted by 2°.
        let drift = 2f64.to_radians();
        let r = yaw_pitch(drift, 0.0);
        let (yaw, pitch) = offset_toward(&c, &r, [1024.0, 576.0]).unwrap();
        assert!((yaw + drift).abs() < 1e-6, "{yaw}");
        assert!(pitch.abs() < 1e-6, "{pitch}");
    }

    #[test]
    fn repeated_clicks_remove_the_drift() {
        let c = cal();
        let p = LearnParams::default();
        let measured = yaw_pitch(3f64.to_radians(), -1f64.to_radians());
        let mut correction = Rotation3::identity();
        for _ in 0..25 {
            let r = correction * measured;
            let l = lesson(&c, &r, [1024.0, 576.0], &p).unwrap();
            correction = l.step * correction;
        }
        let err = c
            .pixel_error_rot(&(correction * measured), [1024.0, 576.0])
            .unwrap();
        assert!(err < 1.0, "{err}");
    }

    #[test]
    fn ignores_clicks_far_away() {
        let c = cal();
        // 20° away: not a correction.
        let r = yaw_pitch(20f64.to_radians(), 0.0);
        assert!(lesson(&c, &r, [1024.0, 576.0], &LearnParams::default()).is_none());
    }
}
