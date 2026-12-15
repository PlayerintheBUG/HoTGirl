//! Screen calibration from head orientation only (no head position).
//!
//! With the head at a fixed point, the nose ray hits the monitor plane at a
//! point that is a projective function of the ray direction: pixel ≅ H · d,
//! where H is a 3×3 homography. It absorbs the monitor's distance, size,
//! position and tilt, and the unknown yaw of the "forward" direction.
//!
//! The ray direction is `d = R(pose) · n0`: the head rotation since the last
//! recenter applied to `n0`, the nose direction at recenter time. Two models
//! are fitted:
//!
//! - **A** (8 parameters): `n0` is the horizontal forward direction, only H
//!   is fitted.
//! - **B** (10 parameters): H plus the two angles of `n0`. It accounts for a
//!   screen center above or below eye level, which model A cannot, because a
//!   homography maps the horizontal head-turn circle onto a straight line.
//!
//! Precision is estimated by leave-one-out: each point is predicted by a model
//! fitted on the others, so the error is measured on a point the fit has not
//! seen.

use nalgebra::{DMatrix, DVector, Matrix3, Rotation3, Vector3};

use crate::Pose;

/// One calibration or test measurement: where the target was on screen
/// (logical pixels, x right, y down) and the head pose while pointing at it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalPoint {
    pub target: [f64; 2],
    pub pose: Pose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// Homography only, nose direction = horizontal forward at recenter.
    A,
    /// Homography plus the nose direction at recenter.
    B,
}

impl Model {
    pub fn label(self) -> &'static str {
        match self {
            Model::A => "A (8 parametri)",
            Model::B => "B (10 parametri)",
        }
    }
}

/// Rotation in the opentrack frame for a pose, `Ry(yaw)·Rx(pitch)·Rz(roll)`,
/// the inverse of [`crate::rotation_to_pose`].
pub fn pose_rotation(p: &Pose) -> Rotation3<f64> {
    Rotation3::from_axis_angle(&Vector3::y_axis(), p.yaw_deg.to_radians())
        * Rotation3::from_axis_angle(&Vector3::x_axis(), p.pitch_deg.to_radians())
        * Rotation3::from_axis_angle(&Vector3::z_axis(), p.roll_deg.to_radians())
}

/// Forward in the opentrack frame (Z points toward the user).
fn forward() -> Vector3<f64> {
    -Vector3::z()
}

/// Nose direction at recenter time for the two model-B angles (radians).
fn nose_dir(a: f64, b: f64) -> Vector3<f64> {
    Rotation3::from_axis_angle(&Vector3::y_axis(), a)
        * Rotation3::from_axis_angle(&Vector3::x_axis(), b)
        * forward()
}

/// A fitted calibration.
#[derive(Debug, Clone, PartialEq)]
pub struct Calibration {
    pub model: Model,
    /// Homography from ray direction to logical pixels.
    pub h: Matrix3<f64>,
    /// Nose direction at recenter time (opentrack frame).
    pub n0: Vector3<f64>,
}

impl Calibration {
    /// Nose ray direction for a pose.
    pub fn direction(&self, pose: &Pose) -> Vector3<f64> {
        pose_rotation(pose) * self.n0
    }

    /// Screen point (logical pixels) the nose points at, or `None` when the
    /// ray is parallel to the screen.
    pub fn project(&self, pose: &Pose) -> Option<[f64; 2]> {
        project(&self.h, &self.direction(pose))
    }

    /// Angle in degrees between the nose ray of `pose` and the ray toward
    /// `target`. Needs no distance or monitor size.
    pub fn angular_error_deg(&self, pose: &Pose, target: [f64; 2]) -> Option<f64> {
        let inv = self.h.try_inverse()?;
        let t = inv * Vector3::new(target[0], target[1], 1.0);
        let d = self.direction(pose);
        let c = (d.dot(&t).abs() / (d.norm() * t.norm())).clamp(-1.0, 1.0);
        Some(c.acos().to_degrees())
    }

    /// Pixel distance between where the nose points and `target`.
    pub fn pixel_error(&self, pose: &Pose, target: [f64; 2]) -> Option<f64> {
        let p = self.project(pose)?;
        Some(((p[0] - target[0]).powi(2) + (p[1] - target[1]).powi(2)).sqrt())
    }
}

fn project(h: &Matrix3<f64>, d: &Vector3<f64>) -> Option<[f64; 2]> {
    let v = h * d;
    if v.z.abs() < 1e-12 {
        return None;
    }
    Some([v.x / v.z, v.y / v.z])
}

/// Error of one point predicted by a model that did not see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldOut {
    pub target: [f64; 2],
    pub predicted: [f64; 2],
    pub pixel_error: f64,
    pub angle_deg: f64,
}

/// Result of a calibration: the model fitted on all points, its residuals
/// and the leave-one-out errors.
#[derive(Debug, Clone)]
pub struct Report {
    pub calibration: Calibration,
    /// Per point, the error of the model fitted on all points (in sample).
    pub fit_pixel_errors: Vec<f64>,
    /// Per point, the leave-one-out error (out of sample).
    pub held_out: Vec<HeldOut>,
}

impl Report {
    pub fn loo_median_deg(&self) -> f64 {
        median(self.held_out.iter().map(|h| h.angle_deg).collect())
    }
    pub fn loo_max_deg(&self) -> f64 {
        self.held_out
            .iter()
            .map(|h| h.angle_deg)
            .fold(0.0, f64::max)
    }
    pub fn loo_median_px(&self) -> f64 {
        median(self.held_out.iter().map(|h| h.pixel_error).collect())
    }
    pub fn loo_max_px(&self) -> f64 {
        self.held_out
            .iter()
            .map(|h| h.pixel_error)
            .fold(0.0, f64::max)
    }
}

pub fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Minimum number of points: model B has 10 parameters, 2 equations each.
pub const MIN_POINTS: usize = 6;

/// Fits a model on `points`.
pub fn fit(points: &[CalPoint], model: Model) -> Option<Calibration> {
    if points.len() < MIN_POINTS {
        return None;
    }
    let rots: Vec<Rotation3<f64>> = points.iter().map(|p| pose_rotation(&p.pose)).collect();
    let targets: Vec<[f64; 2]> = points.iter().map(|p| p.target).collect();

    // Normalize the pixels (zero mean, mean distance √2) for conditioning.
    let tp = normalizer(&targets);
    let ntargets: Vec<[f64; 2]> = targets.iter().map(|t| apply2(&tp, *t)).collect();

    let n0 = forward();
    let h0 = dlt(&rots.iter().map(|r| r * n0).collect::<Vec<_>>(), &ntargets)?;
    if h0[(2, 2)].abs() < 1e-9 {
        return None;
    }
    let h0 = h0 / h0[(2, 2)];

    let mut params: Vec<f64> = h0.iter().take(8).copied().collect();
    // nalgebra iterates column-major: map back accordingly in `unpack`.
    if model == Model::B {
        params.push(0.0);
        params.push(0.0);
    }
    let residuals = |p: &[f64]| -> Vec<f64> {
        let (h, n) = unpack(p);
        let mut r = Vec::with_capacity(2 * rots.len());
        for (rot, t) in rots.iter().zip(&ntargets) {
            match project(&h, &(rot * n)) {
                Some(q) => {
                    r.push(q[0] - t[0]);
                    r.push(q[1] - t[1]);
                }
                None => {
                    r.push(1e3);
                    r.push(1e3);
                }
            }
        }
        r
    };
    let params = levenberg_marquardt(params, residuals, 200);
    let (hn, n0) = unpack(&params);
    let tp_inv = tp.try_inverse()?;
    Some(Calibration {
        model,
        h: tp_inv * hn,
        n0,
    })
}

/// Fits on all points and measures the leave-one-out error.
pub fn calibrate(points: &[CalPoint], model: Model) -> Option<Report> {
    let calibration = fit(points, model)?;
    let fit_pixel_errors = points
        .iter()
        .map(|p| {
            calibration
                .pixel_error(&p.pose, p.target)
                .unwrap_or(f64::INFINITY)
        })
        .collect();
    let mut held_out = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let rest: Vec<CalPoint> = points
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .map(|(_, p)| *p)
            .collect();
        let p = points[i];
        let (predicted, pixel_error, angle_deg) = match fit(&rest, model) {
            Some(c) => (
                c.project(&p.pose).unwrap_or([f64::NAN, f64::NAN]),
                c.pixel_error(&p.pose, p.target).unwrap_or(f64::INFINITY),
                c.angular_error_deg(&p.pose, p.target)
                    .unwrap_or(f64::INFINITY),
            ),
            None => ([f64::NAN, f64::NAN], f64::INFINITY, f64::INFINITY),
        };
        held_out.push(HeldOut {
            target: p.target,
            predicted,
            pixel_error,
            angle_deg,
        });
    }
    Some(Report {
        calibration,
        fit_pixel_errors,
        held_out,
    })
}

/// Fits both models and returns them, the one with the lower leave-one-out
/// median angle first.
pub fn calibrate_best(points: &[CalPoint]) -> Vec<Report> {
    let mut reports: Vec<Report> = [Model::A, Model::B]
        .into_iter()
        .filter_map(|m| calibrate(points, m))
        .collect();
    reports.sort_by(|a, b| a.loo_median_deg().total_cmp(&b.loo_median_deg()));
    reports
}

fn unpack(p: &[f64]) -> (Matrix3<f64>, Vector3<f64>) {
    // Column-major, as produced by `Matrix3::iter`; the last entry is 1.
    let h = Matrix3::new(p[0], p[3], p[6], p[1], p[4], p[7], p[2], p[5], 1.0);
    let n = if p.len() >= 10 {
        nose_dir(p[8], p[9])
    } else {
        forward()
    };
    (h, n)
}

fn normalizer(pts: &[[f64; 2]]) -> Matrix3<f64> {
    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let cy = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let mean_dist = pts
        .iter()
        .map(|p| ((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt())
        .sum::<f64>()
        / n;
    let s = if mean_dist > 1e-12 {
        std::f64::consts::SQRT_2 / mean_dist
    } else {
        1.0
    };
    Matrix3::new(s, 0.0, -s * cx, 0.0, s, -s * cy, 0.0, 0.0, 1.0)
}

fn apply2(m: &Matrix3<f64>, p: [f64; 2]) -> [f64; 2] {
    let v = m * Vector3::new(p[0], p[1], 1.0);
    [v.x / v.z, v.y / v.z]
}

/// Direct linear transform: H with `t ≅ H·d` for each pair.
fn dlt(dirs: &[Vector3<f64>], targets: &[[f64; 2]]) -> Option<Matrix3<f64>> {
    let n = dirs.len();
    let mut a = DMatrix::<f64>::zeros(2 * n, 9);
    for (i, (d, t)) in dirs.iter().zip(targets).enumerate() {
        let (u, v) = (t[0], t[1]);
        for k in 0..3 {
            // Row 1: h2·d · ... standard DLT with w' = 1.
            a[(2 * i, 3 + k)] = -d[k];
            a[(2 * i, 6 + k)] = v * d[k];
            a[(2 * i + 1, k)] = d[k];
            a[(2 * i + 1, 6 + k)] = -u * d[k];
        }
    }
    let svd = a.svd(false, true);
    let v_t = svd.v_t?;
    let (idx, _) = svd
        .singular_values
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))?;
    let h = v_t.row(idx);
    // Row-major h: [h11 h12 h13 h21 ... h33].
    Some(Matrix3::new(
        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], h[8],
    ))
}

/// Minimizes the sum of squared residuals with a numeric Jacobian.
fn levenberg_marquardt<F>(mut p: Vec<f64>, f: F, iterations: usize) -> Vec<f64>
where
    F: Fn(&[f64]) -> Vec<f64>,
{
    let cost = |r: &[f64]| r.iter().map(|x| x * x).sum::<f64>();
    let mut r = f(&p);
    let mut c = cost(&r);
    let mut lambda = 1e-3;
    for _ in 0..iterations {
        let m = r.len();
        let n = p.len();
        let mut j = DMatrix::<f64>::zeros(m, n);
        for k in 0..n {
            let step = 1e-6 * p[k].abs().max(1e-3);
            let mut pp = p.clone();
            pp[k] += step;
            let rp = f(&pp);
            pp[k] = p[k] - step;
            let rm = f(&pp);
            for i in 0..m {
                j[(i, k)] = (rp[i] - rm[i]) / (2.0 * step);
            }
        }
        let jt = j.transpose();
        let jtj = &jt * &j;
        let g = &jt * DVector::from_vec(r.clone());
        let mut improved = false;
        for _ in 0..10 {
            let mut a = jtj.clone();
            for k in 0..n {
                a[(k, k)] += lambda * jtj[(k, k)].max(1e-9);
            }
            let Some(delta) = a.lu().solve(&(-&g)) else {
                lambda *= 10.0;
                continue;
            };
            let candidate: Vec<f64> = p.iter().zip(delta.iter()).map(|(a, b)| a + b).collect();
            let rc = f(&candidate);
            let cc = cost(&rc);
            if cc < c {
                let rel = (c - cc) / c.max(1e-30);
                p = candidate;
                r = rc;
                c = cc;
                lambda = (lambda / 10.0).max(1e-12);
                improved = true;
                if rel < 1e-12 {
                    return p;
                }
                break;
            }
            lambda *= 10.0;
        }
        if !improved {
            break;
        }
    }
    p
}

/// Standard 3×3 grid of targets at 10 %, 50 % and 90 % of the screen, center
/// first (it is also where the user recenters).
pub fn grid_targets(width: f64, height: f64) -> Vec<[f64; 2]> {
    let xs = [0.1, 0.5, 0.9];
    let ys = [0.1, 0.5, 0.9];
    let mut out = vec![[0.5 * width, 0.5 * height]];
    for &y in &ys {
        for &x in &xs {
            if x == 0.5 && y == 0.5 {
                continue;
            }
            out.push([x * width, y * height]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rotation_to_pose;
    use nalgebra::UnitQuaternion;

    /// Synthetic setup: head at the origin, 27" 16:9 monitor (597×336 mm,
    /// 2560×1440 px) 500 mm away, its center `drop_mm` below eye level.
    struct Setup {
        dist: f64,
        drop_mm: f64,
        n0: Vector3<f64>,
    }

    const W: f64 = 2560.0;
    const H: f64 = 1440.0;
    const MM_PER_PX: f64 = 597.0 / 2560.0;

    impl Setup {
        fn screen_point(&self, t: [f64; 2]) -> Vector3<f64> {
            Vector3::new(
                (t[0] - W / 2.0) * MM_PER_PX,
                -(t[1] - H / 2.0) * MM_PER_PX - self.drop_mm,
                -self.dist,
            )
        }

        /// Pose that points the nose (n0) at `t`, with some head roll.
        fn pose_for(&self, t: [f64; 2], roll_deg: f64) -> Pose {
            let dir = self.screen_point(t).normalize();
            let r = Rotation3::rotation_between(&self.n0, &dir).unwrap();
            let roll = Rotation3::from_axis_angle(
                &nalgebra::Unit::new_normalize(dir),
                roll_deg.to_radians(),
            );
            rotation_to_pose((roll * r).matrix())
        }

        fn points(&self, targets: &[[f64; 2]]) -> Vec<CalPoint> {
            targets
                .iter()
                .enumerate()
                .map(|(i, &t)| CalPoint {
                    target: t,
                    pose: self.pose_for(t, (i as f64 - 4.0) * 1.5),
                })
                .collect()
        }
    }

    #[test]
    fn pose_rotation_inverts_rotation_to_pose() {
        let q = UnitQuaternion::from_euler_angles(0.2, -0.3, 0.5);
        let m = q.to_rotation_matrix();
        let back = pose_rotation(&rotation_to_pose(m.matrix()));
        assert!((back.matrix() - m.matrix()).abs().max() < 1e-9);
    }

    #[test]
    fn model_a_exact_when_screen_at_eye_level() {
        let s = Setup {
            dist: 500.0,
            drop_mm: 0.0,
            n0: -Vector3::z(),
        };
        let pts = s.points(&grid_targets(W, H));
        let rep = calibrate(&pts, Model::A).unwrap();
        assert!(rep.loo_max_px() < 0.5, "{:?}", rep.held_out);
        assert!(rep.loo_max_deg() < 0.02);
    }

    #[test]
    fn model_b_handles_screen_below_eyes_and_tilted_nose() {
        // Screen center 90 mm below the eyes; at recenter the user looks at
        // it, so n0 points down about 10°, and a bit sideways.
        let s = Setup {
            dist: 500.0,
            drop_mm: 90.0,
            n0: nose_dir(3f64.to_radians(), -10f64.to_radians()),
        };
        let pts = s.points(&grid_targets(W, H));
        let a = calibrate(&pts, Model::A).unwrap();
        let b = calibrate(&pts, Model::B).unwrap();
        assert!(b.loo_max_px() < 1.0, "B {:?}", b.held_out);
        assert!(
            a.loo_max_px() > 5.0 * b.loo_max_px().max(0.1),
            "A should be visibly worse: A {} B {}",
            a.loo_max_px(),
            b.loo_max_px()
        );
        let best = calibrate_best(&pts);
        assert_eq!(best[0].calibration.model, Model::B);
        // Held-out projection of a point never used.
        let t = [0.3 * W, 0.7 * H];
        let p = b.calibration.project(&s.pose_for(t, 0.0)).unwrap();
        assert!(
            (p[0] - t[0]).abs() < 1.0 && (p[1] - t[1]).abs() < 1.0,
            "{p:?}"
        );
    }

    #[test]
    fn noise_gives_errors_of_the_same_size() {
        // 0.3° of pointing noise should give leave-one-out errors of a
        // similar size, not hide them and not blow them up.
        let s = Setup {
            dist: 500.0,
            drop_mm: 60.0,
            n0: nose_dir(0.0, -7f64.to_radians()),
        };
        let mut pts = s.points(&grid_targets(W, H));
        let noise = [
            (0.2, -0.3),
            (-0.3, 0.1),
            (0.25, 0.2),
            (-0.1, -0.3),
            (0.3, 0.0),
            (0.0, 0.3),
            (-0.25, -0.15),
            (0.15, 0.25),
            (-0.2, 0.2),
        ];
        for (p, (dy, dp)) in pts.iter_mut().zip(noise) {
            p.pose.yaw_deg += dy;
            p.pose.pitch_deg += dp;
        }
        let best = &calibrate_best(&pts)[0];
        let med = best.loo_median_deg();
        assert!(med > 0.1 && med < 1.5, "median {med}");
    }

    #[test]
    fn too_few_points() {
        let s = Setup {
            dist: 500.0,
            drop_mm: 0.0,
            n0: -Vector3::z(),
        };
        let pts = s.points(&grid_targets(W, H)[..4]);
        assert!(fit(&pts, Model::A).is_none());
    }
}
