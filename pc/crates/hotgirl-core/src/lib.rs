//! Core state for the head tracker: clock synchronization, sample buffering
//! and pose extraction. No I/O here; transport and UI live elsewhere.

use std::collections::VecDeque;

use nalgebra::{Matrix3, Quaternion, UnitQuaternion, Vector3};

use hotgirl_protocol::{Pong, Sample};

pub mod calib;
pub mod filter;
pub mod flick;
pub mod learn;

/// Estimates the phone-clock offset from ping/pong exchanges.
///
/// For each pong: `rtt = recv_ts - t_pc` (PC clock) and
/// `offset = t_phone - (t_pc + recv_ts) / 2`, i.e. phone clock minus PC clock,
/// assuming the phone answers instantly. Only pongs with the smallest round
/// trips in a sliding window are trusted, because those are the ones least
/// distorted by queueing.
#[derive(Debug, Clone)]
pub struct ClockSync {
    window: VecDeque<(u64, i64)>,
    capacity: usize,
}

impl ClockSync {
    pub fn new() -> Self {
        Self::with_capacity(64)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            window: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Feeds a pong and returns `(rtt_ns, offset_ns)`.
    pub fn on_pong(&mut self, pong: &Pong, recv_ts_ns: i64) -> (u64, i64) {
        let rtt = (recv_ts_ns - pong.t_pc_ns).max(0) as u64;
        let offset = pong.t_phone_ns - (pong.t_pc_ns + recv_ts_ns) / 2;
        self.window.push_back((rtt, offset));
        while self.window.len() > self.capacity {
            self.window.pop_front();
        }
        (rtt, offset)
    }

    /// Phone clock minus PC clock, in nanoseconds, from the lowest-RTT pongs.
    /// Returns `None` until at least one pong has been received.
    pub fn offset_ns(&self) -> Option<i64> {
        if self.window.is_empty() {
            return None;
        }
        let best_rtt = self.window.iter().map(|&(rtt, _)| rtt).min().unwrap();
        // Tolerate samples within 1 ms of the best round trip.
        let tol = best_rtt.saturating_add(1_000_000);
        let mut sum = 0i128;
        let mut n = 0u32;
        for &(rtt, offset) in &self.window {
            if rtt <= tol {
                sum += offset as i128;
                n += 1;
            }
        }
        Some((sum / n as i128) as i64)
    }

    pub fn best_rtt_ns(&self) -> Option<u64> {
        self.window.iter().map(|&(rtt, _)| rtt).min()
    }
}

impl Default for ClockSync {
    fn default() -> Self {
        Self::new()
    }
}

/// Time-ordered ring buffer of IMU samples, keyed by the phone event time
/// (`Sample::event_ts_ns`). The phone clock is monotonic, so the order does
/// not depend on the PC-side clock offset estimate, which changes over time.
/// Convert PC times with [`ClockSync::offset_ns`] before querying.
#[derive(Debug)]
pub struct SampleBuffer {
    samples: VecDeque<Sample>,
    capacity: usize,
}

/// How far back (phone clock) a sample may be before the buffer treats it as
/// a restart of the phone clock (reboot) instead of a late UDP datagram.
const CLOCK_RESET_NS: i64 = 1_000_000_000;

impl SampleBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Appends a sample. Returns `false`, and drops the sample, if it is not
    /// newer than the latest one (late or duplicated datagram). A sample more
    /// than a second older than the latest one is taken as a phone clock reset:
    /// the buffer is cleared and the sample accepted.
    pub fn push(&mut self, sample: Sample) -> bool {
        if let Some(last) = self.samples.back() {
            let ts = sample.event_ts_ns;
            if ts < last.event_ts_ns - CLOCK_RESET_NS {
                self.samples.clear();
            } else if ts <= last.event_ts_ns {
                return false;
            }
        }
        self.samples.push_back(sample);
        while self.samples.len() > self.capacity {
            self.samples.pop_front();
        }
        true
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn latest(&self) -> Option<&Sample> {
        self.samples.back()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// The newest sample with `event_ts_ns <= ts_phone_ns`, for aligning
    /// slower webcam frames with the IMU stream.
    pub fn at_or_before(&self, ts_phone_ns: i64) -> Option<&Sample> {
        let idx = self
            .samples
            .partition_point(|s| s.event_ts_ns <= ts_phone_ns);
        idx.checked_sub(1).map(|i| &self.samples[i])
    }
}

/// Head pose in opentrack convention: x/y/z in meters, yaw/pitch/roll in
/// degrees. Yaw rotates about the vertical (Y up) axis, pitch about the
/// horizontal (X right) axis, roll about the view axis (Z).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub roll_deg: f64,
}

/// Decomposes a rotation, given in the opentrack world frame (X right, Y up,
/// Z toward the user), into yaw/pitch/roll degrees composed as
/// `R = Ry(yaw) * Rx(pitch) * Rz(roll)`.
pub fn rotation_to_pose(m: &Matrix3<f64>) -> Pose {
    let pitch = (-m[(1, 2)]).clamp(-1.0, 1.0).asin();
    let yaw = m[(0, 2)].atan2(m[(2, 2)]);
    let roll = m[(1, 0)].atan2(m[(1, 1)]);
    Pose {
        yaw_deg: yaw.to_degrees(),
        pitch_deg: pitch.to_degrees(),
        roll_deg: roll.to_degrees(),
        ..Pose::default()
    }
}

/// Converts the x/y/z/w quaternion sent by the phone into a unit quaternion.
/// It rotates phone (device) coordinates into the Android world frame:
/// X east, Y north, Z up (for `GAME_ROTATION_VECTOR` "north" is arbitrary).
pub fn android_quat(quat: [f32; 4]) -> UnitQuaternion<f64> {
    UnitQuaternion::from_quaternion(Quaternion::new(
        quat[3] as f64,
        quat[0] as f64,
        quat[1] as f64,
        quat[2] as f64,
    ))
}

/// Which axis of the phone points forward (where the nose points) once the
/// phone is mounted on the head. Android device axes: X to the right of the
/// screen, Y toward the top of the phone, Z out of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForwardAxis {
    /// Screen facing forward (phone on the forehead, screen outward).
    #[default]
    ScreenOut,
    /// Back of the phone facing forward (phone on the back of the head).
    ScreenIn,
    /// Top edge of the phone facing forward (phone lying on top of the head).
    Top,
    /// Bottom edge of the phone facing forward.
    Bottom,
}

impl ForwardAxis {
    /// Stable name for configuration files.
    pub fn id(self) -> &'static str {
        match self {
            ForwardAxis::ScreenOut => "screen_out",
            ForwardAxis::ScreenIn => "screen_in",
            ForwardAxis::Top => "top",
            ForwardAxis::Bottom => "bottom",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub const ALL: [ForwardAxis; 4] = [
        ForwardAxis::ScreenOut,
        ForwardAxis::ScreenIn,
        ForwardAxis::Top,
        ForwardAxis::Bottom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ForwardAxis::ScreenOut => "Schermo in avanti",
            ForwardAxis::ScreenIn => "Retro in avanti",
            ForwardAxis::Top => "Lato alto in avanti",
            ForwardAxis::Bottom => "Lato basso in avanti",
        }
    }

    fn device_vector(self) -> Vector3<f64> {
        match self {
            ForwardAxis::ScreenOut => Vector3::z(),
            ForwardAxis::ScreenIn => -Vector3::z(),
            ForwardAxis::Top => Vector3::y(),
            ForwardAxis::Bottom => -Vector3::y(),
        }
    }
}

/// Turns absolute phone orientations into head poses relative to a
/// reference ("center") orientation, expressed in the opentrack frame.
///
/// The Android world frame has Z up; opentrack wants Y up and Z toward the
/// user. The reference fixes which horizontal direction counts as forward:
/// the horizontal projection of the phone's [`ForwardAxis`] at recenter time.
/// Rotations are measured in the world frame, so yaw is always a turn about
/// the true vertical, whatever the phone mount.
#[derive(Debug, Clone)]
pub struct HeadFrame {
    forward: ForwardAxis,
    reference: Option<UnitQuaternion<f64>>,
    /// Rows: right, up, toward-user, as Android world vectors.
    basis: Matrix3<f64>,
}

impl HeadFrame {
    pub fn new(forward: ForwardAxis) -> Self {
        Self {
            forward,
            reference: None,
            basis: Matrix3::identity(),
        }
    }

    pub fn forward(&self) -> ForwardAxis {
        self.forward
    }

    /// Changes the mount axis; takes effect at the next sample, which also
    /// becomes the new center.
    pub fn set_forward(&mut self, forward: ForwardAxis) {
        self.forward = forward;
        self.reference = None;
    }

    /// The next sample becomes the center (yaw = pitch = roll = 0).
    pub fn recenter(&mut self) {
        self.reference = None;
    }

    pub fn is_centered(&self) -> bool {
        self.reference.is_some()
    }

    /// The phone orientation that is the center, as `[x, y, z, w]`.
    pub fn reference(&self) -> Option<[f64; 4]> {
        self.reference.map(|q| [q.i, q.j, q.k, q.w])
    }

    /// Restores a center saved with [`reference`](Self::reference), so that
    /// poses are measured in the same frame as in an earlier session. The
    /// phone's fused orientation keeps its yaw reference only while its
    /// sensor runs, so after a phone restart the frame can differ by a turn
    /// around the vertical: re-anchoring corrects exactly that.
    pub fn restore_reference(&mut self, xyzw: [f64; 4]) {
        let q = UnitQuaternion::from_quaternion(nalgebra::Quaternion::new(
            xyzw[3], xyzw[0], xyzw[1], xyzw[2],
        ));
        self.set_reference(q);
    }

    /// Head pose for a phone quaternion. The first sample after construction
    /// or [`recenter`](Self::recenter) becomes the reference.
    pub fn pose(&mut self, quat: [f32; 4]) -> Pose {
        let q = android_quat(quat);
        let reference = match self.reference {
            Some(r) => r,
            None => {
                self.set_reference(q);
                q
            }
        };
        let delta = (q * reference.inverse()).to_rotation_matrix();
        let m = self.basis * delta.matrix() * self.basis.transpose();
        rotation_to_pose(&m)
    }

    fn set_reference(&mut self, q: UnitQuaternion<f64>) {
        let up = Vector3::z();
        // Fall back to other device axes if the chosen one is close to vertical.
        let candidates = [
            self.forward.device_vector(),
            Vector3::y(),
            Vector3::z(),
            Vector3::x(),
        ];
        let mut forward = Vector3::y();
        for axis in candidates {
            let mut f = q * axis;
            f.z = 0.0;
            if f.norm() > 0.2 {
                forward = f.normalize();
                break;
            }
        }
        let right = forward.cross(&up);
        let toward_user = -forward;
        self.basis =
            Matrix3::from_rows(&[right.transpose(), up.transpose(), toward_user.transpose()]);
        self.reference = Some(q);
    }
}

impl Default for HeadFrame {
    fn default() -> Self {
        Self::new(ForwardAxis::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::{Rotation3, UnitQuaternion};

    fn to_wire(q: UnitQuaternion<f64>) -> [f32; 4] {
        [q.i as f32, q.j as f32, q.k as f32, q.w as f32]
    }

    /// Phone upright, screen facing `heading_deg` (0 = north, 90 = west,
    /// counter-clockwise seen from above), as Android would report it.
    fn upright_phone(heading_deg: f64) -> UnitQuaternion<f64> {
        // Columns: device X, Y, Z in world coordinates for heading 0.
        let base = Rotation3::from_matrix_unchecked(Matrix3::from_columns(&[
            -Vector3::x(),
            Vector3::z(),
            Vector3::y(),
        ]));
        let turn = Rotation3::from_axis_angle(&Vector3::z_axis(), heading_deg.to_radians());
        UnitQuaternion::from_rotation_matrix(&(turn * base))
    }

    fn assert_pose(p: Pose, yaw: f64, pitch: f64, roll: f64) {
        assert!((p.yaw_deg - yaw).abs() < 1e-3, "yaw {yaw} vs {p:?}");
        assert!((p.pitch_deg - pitch).abs() < 1e-3, "pitch {pitch} vs {p:?}");
        assert!((p.roll_deg - roll).abs() < 1e-3, "roll {roll} vs {p:?}");
    }

    #[test]
    fn clock_sync_offset_and_rtt() {
        let mut sync = ClockSync::new();
        // PC clock at ping send = 1_000_000; phone answers at phone 5_000_000.
        // PC receives at 1_400_000 → rtt 400_000,
        // offset = 5_000_000 - 1_200_000 = 3_800_000.
        let pong = Pong {
            t_pc_ns: 1_000_000,
            t_phone_ns: 5_000_000,
        };
        let (rtt, offset) = sync.on_pong(&pong, 1_400_000);
        assert_eq!(rtt, 400_000);
        assert_eq!(offset, 3_800_000);
        assert_eq!(sync.offset_ns(), Some(3_800_000));
        assert_eq!(sync.best_rtt_ns(), Some(400_000));
    }

    #[test]
    fn clock_sync_prefers_low_rtt() {
        let mut sync = ClockSync::with_capacity(4);
        sync.on_pong(
            &Pong {
                t_pc_ns: 0,
                t_phone_ns: 10_000_000,
            },
            10_000_000,
        );
        sync.on_pong(
            &Pong {
                t_pc_ns: 20_000_000,
                t_phone_ns: 35_000_000,
            },
            20_100_000,
        );
        // Second pong: rtt 100_000, offset 14_950_000, wins over the noisy first.
        assert_eq!(sync.offset_ns(), Some(14_950_000));
    }

    fn mk(ts: i64) -> Sample {
        Sample {
            seq: 0,
            event_ts_ns: ts,
            sent_ts_ns: ts,
            quat: [0.0, 0.0, 0.0, 1.0],
            accuracy: -1.0,
        }
    }

    #[test]
    fn sample_buffer_ordered_access() {
        let mut buf = SampleBuffer::new(8);
        assert!(buf.push(mk(100)));
        assert!(buf.push(mk(200)));
        assert!(buf.push(mk(300)));
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.at_or_before(250).unwrap().event_ts_ns, 200);
        assert_eq!(buf.at_or_before(300).unwrap().event_ts_ns, 300);
        assert_eq!(buf.at_or_before(50), None);
        assert_eq!(buf.latest().unwrap().event_ts_ns, 300);
    }

    #[test]
    fn sample_buffer_drops_late_datagrams() {
        let mut buf = SampleBuffer::new(8);
        buf.push(mk(100));
        buf.push(mk(200));
        buf.push(mk(300));
        assert!(!buf.push(mk(250)), "late sample must be dropped");
        assert!(!buf.push(mk(300)), "duplicate must be dropped");
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.latest().unwrap().event_ts_ns, 300);
        assert_eq!(buf.at_or_before(320).unwrap().event_ts_ns, 300);
    }

    #[test]
    fn sample_buffer_accepts_clock_reset() {
        let mut buf = SampleBuffer::new(8);
        buf.push(mk(5_000_000_000));
        buf.push(mk(5_010_000_000));
        assert!(buf.push(mk(1_000)), "phone reboot restarts its clock");
        assert_eq!(buf.len(), 1);
    }

    #[test]
    fn sample_buffer_capacity() {
        let mut buf = SampleBuffer::new(2);
        buf.push(mk(1));
        buf.push(mk(2));
        buf.push(mk(3));
        assert_eq!(buf.len(), 2);
        assert_eq!(buf.at_or_before(1), None);
    }

    #[test]
    fn rotation_to_pose_roundtrip() {
        for &(y, p, r) in &[
            (0.0, 0.0, 0.0),
            (30.0, 0.0, 0.0),
            (0.0, 15.0, 0.0),
            (0.0, 0.0, -10.0),
            (25.0, 12.0, 5.0),
            (-40.0, -20.0, 30.0),
        ] {
            let rot = Rotation3::from_axis_angle(&Vector3::y_axis(), f64::to_radians(y))
                * Rotation3::from_axis_angle(&Vector3::x_axis(), f64::to_radians(p))
                * Rotation3::from_axis_angle(&Vector3::z_axis(), f64::to_radians(r));
            assert_pose(rotation_to_pose(rot.matrix()), y, p, r);
        }
    }

    #[test]
    fn first_sample_is_center() {
        let mut frame = HeadFrame::default();
        assert!(!frame.is_centered());
        assert_pose(frame.pose(to_wire(upright_phone(37.0))), 0.0, 0.0, 0.0);
        assert!(frame.is_centered());
    }

    #[test]
    fn turning_about_android_vertical_is_yaw() {
        // Regression: Android's world frame is Z up, a turn about it used to
        // come out as roll.
        for start in [0.0, 90.0, -135.0] {
            let mut frame = HeadFrame::default();
            frame.pose(to_wire(upright_phone(start)));
            let p = frame.pose(to_wire(upright_phone(start + 30.0)));
            assert_pose(p, 30.0, 0.0, 0.0);
        }
    }

    #[test]
    fn nodding_is_pitch_and_tilting_is_roll() {
        let mut frame = HeadFrame::default();
        let center = upright_phone(0.0);
        frame.pose(to_wire(center));
        // Facing north, the head's right is east (world X): nodding turns
        // about it.
        let nod = UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 20f64.to_radians());
        let p = frame.pose(to_wire(nod * center));
        assert_pose(p, 0.0, 20.0, 0.0);
        // Tilting the head turns about the forward axis (world Y = north).
        let tilt = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), 15f64.to_radians());
        let p = frame.pose(to_wire(tilt * center));
        assert!(p.yaw_deg.abs() < 1e-3 && p.pitch_deg.abs() < 1e-3, "{p:?}");
        assert!((p.roll_deg.abs() - 15.0).abs() < 1e-3, "{p:?}");
    }

    #[test]
    fn recenter_and_mount_axis() {
        let mut frame = HeadFrame::new(ForwardAxis::Top);
        // Phone flat on top of the head, top edge pointing west.
        let flat = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 90f64.to_radians());
        frame.pose(to_wire(flat));
        let turn = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), (-25f64).to_radians());
        assert_pose(frame.pose(to_wire(turn * flat)), -25.0, 0.0, 0.0);
        frame.recenter();
        assert_pose(frame.pose(to_wire(turn * flat)), 0.0, 0.0, 0.0);
    }

    #[test]
    fn restored_reference_gives_the_same_frame() {
        let mut frame = HeadFrame::new(ForwardAxis::ScreenOut);
        let start = UnitQuaternion::from_euler_angles(0.3, -0.2, 1.1);
        frame.pose(to_wire(start));
        let saved = frame.reference().unwrap();
        let q = UnitQuaternion::from_euler_angles(0.1, 0.25, 0.7);
        let before = frame.pose(to_wire(q));
        let mut other = HeadFrame::new(ForwardAxis::ScreenOut);
        other.restore_reference(saved);
        let after = other.pose(to_wire(q));
        assert!((before.yaw_deg - after.yaw_deg).abs() < 1e-3);
        assert!((before.pitch_deg - after.pitch_deg).abs() < 1e-3);
        assert!((before.roll_deg - after.roll_deg).abs() < 1e-3);
        assert_eq!(
            ForwardAxis::from_id(ForwardAxis::Top.id()),
            Some(ForwardAxis::Top)
        );
    }
}
