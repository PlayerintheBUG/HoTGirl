//! Wire format of the phone→PC UDP stream and of the opentrack output packets.
//!
//! All integers are little-endian. Every datagram starts with a fixed-size
//! [`HEADER_LEN`] header followed by a kind-specific payload.

pub const OPENTRACK_DEFAULT_PORT: u16 = 4242;
pub const OPENTRACK_PACKET_LEN: usize = 48;

pub const HEADER_LEN: usize = 16;
pub const SAMPLE_PAYLOAD_LEN: usize = 28;
pub const PING_PAYLOAD_LEN: usize = 8;
pub const PONG_PAYLOAD_LEN: usize = 16;
pub const SET_RATE_PAYLOAD_LEN: usize = 8;
pub const ANNOUNCE_PAYLOAD_LEN: usize = 64;
pub const PC_STATUS_PAYLOAD_LEN: usize = 8;
pub const PHONE_STATUS_PAYLOAD_LEN: usize = 16;
/// Longest PC name an [`Announce`] carries, in bytes.
pub const MAX_NAME_LEN: usize = ANNOUNCE_PAYLOAD_LEN - 3;

pub const MAGIC: u32 = 0x4854_4752; // "HTGR"
pub const VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Sample = 1,
    Ping = 2,
    Pong = 3,
    SetRate = 4,
    Discover = 5,
    Announce = 6,
    PcStatus = 7,
    PhoneStatus = 8,
}

impl Kind {
    pub fn from_u8(v: u8) -> Option<Kind> {
        match v {
            1 => Some(Kind::Sample),
            2 => Some(Kind::Ping),
            3 => Some(Kind::Pong),
            4 => Some(Kind::SetRate),
            5 => Some(Kind::Discover),
            6 => Some(Kind::Announce),
            7 => Some(Kind::PcStatus),
            8 => Some(Kind::PhoneStatus),
            _ => None,
        }
    }
}

/// One IMU orientation sample produced by the phone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Wrap-around sequence number from the header, for loss measurement.
    pub seq: u16,
    /// Sensor event time, in phone `elapsedRealtimeNanos` clock.
    pub event_ts_ns: i64,
    /// Phone send time (`elapsedRealtimeNanos`), from the header. Lets the PC
    /// tell sensor delivery delay apart from network delay.
    pub sent_ts_ns: i64,
    /// Rotation quaternion, x/y/z/w, phone frame.
    pub quat: [f32; 4],
    /// Android `SensorEvent.accuracy` status (0 unreliable … 3 high), sent as
    /// a float; negative if unknown. Not an angle.
    pub accuracy: f32,
}

/// PC→phone ping, echoed by the phone as a [`Kind::Pong`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ping {
    /// PC monotonic time at ping creation, in PC clock nanoseconds.
    pub t_pc_ns: i64,
}

/// Phone→PC reply to a [`Ping`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pong {
    /// Echoed `t_pc_ns` from the ping.
    pub t_pc_ns: i64,
    /// Phone clock at pong creation.
    pub t_phone_ns: i64,
}

/// PC→phone request for a sensor sampling rate. Sent again every second,
/// so a phone restarted meanwhile picks it up; the phone acts only on a
/// change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetRate {
    /// Samples per second; 0 means the fastest rate the sensor offers.
    pub rate_hz: u32,
}

/// PC→phone answer to a [`Kind::Discover`] broadcast (which has no
/// payload): where the PC listens and what it is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announce {
    pub port: u16,
    /// UTF-8, at most [`MAX_NAME_LEN`] bytes.
    pub name: String,
}

/// Something the PC did, for the phone's vibration feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PcEvent {
    None = 0,
    Reanchored = 1,
    StickerRecorded = 2,
    MouseOn = 3,
    MouseOff = 4,
}

impl PcEvent {
    pub fn from_u8(v: u8) -> PcEvent {
        match v {
            1 => PcEvent::Reanchored,
            2 => PcEvent::StickerRecorded,
            3 => PcEvent::MouseOn,
            4 => PcEvent::MouseOff,
            _ => PcEvent::None,
        }
    }
}

/// PC→phone, with every ping: what the phone shows about the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcStatus {
    /// Best ping round trip, in µs; 0 if unknown.
    pub rtt_us: u32,
    pub mouse_on: bool,
    pub calibrated: bool,
    /// The latest event and its counter: the phone reacts when the counter
    /// changes, so a lost packet only delays the feedback.
    pub event: PcEvent,
    pub event_seq: u16,
}

/// Phone→PC, about once a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneStatus {
    /// 0…100, or 255 if unknown.
    pub battery_pct: u8,
    pub charging: bool,
    /// Battery temperature in tenths of °C; i16::MIN if unknown.
    pub temp_decic: i16,
    /// Battery current in mA, negative while discharging; i32::MIN if unknown.
    pub current_ma: i32,
    /// Samples actually sent in the last second.
    pub measured_hz: u16,
    /// Sensor in use, see the Android app's sensor list.
    pub sensor: u8,
    /// Rate picked on the phone: counter of changes there (0 = none since
    /// start) and the value (Hz, 0 = fastest). The PC adopts the value when
    /// the counter changes.
    pub rate_choice_seq: u16,
    pub rate_choice_hz: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Packet {
    Sample(Sample),
    Ping(Ping),
    Pong(Pong),
    SetRate(SetRate),
    Discover,
    Announce(Announce),
    PcStatus(PcStatus),
    PhoneStatus(PhoneStatus),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError;

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid packet")
    }
}

impl std::error::Error for DecodeError {}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn read_i64_le(b: &[u8], off: usize) -> i64 {
    i64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

fn read_f32_le(b: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn write_header(buf: &mut [u8], kind: Kind, seq: u16, sent_ts_ns: i64) {
    buf[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    buf[4] = VERSION;
    buf[5] = kind as u8;
    buf[6..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..16].copy_from_slice(&sent_ts_ns.to_le_bytes());
}

pub fn encode_sample(s: &Sample, out: &mut [u8; HEADER_LEN + SAMPLE_PAYLOAD_LEN]) {
    write_header(out, Kind::Sample, s.seq, s.sent_ts_ns);
    out[16..24].copy_from_slice(&s.event_ts_ns.to_le_bytes());
    for (i, v) in s.quat.iter().enumerate() {
        out[24 + i * 4..28 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    out[40..44].copy_from_slice(&s.accuracy.to_le_bytes());
}

pub fn encode_ping(
    seq: u16,
    sent_ts_ns: i64,
    p: &Ping,
    out: &mut [u8; HEADER_LEN + PING_PAYLOAD_LEN],
) {
    write_header(out, Kind::Ping, seq, sent_ts_ns);
    out[16..24].copy_from_slice(&p.t_pc_ns.to_le_bytes());
}

pub fn encode_pong(
    seq: u16,
    sent_ts_ns: i64,
    p: &Pong,
    out: &mut [u8; HEADER_LEN + PONG_PAYLOAD_LEN],
) {
    write_header(out, Kind::Pong, seq, sent_ts_ns);
    out[16..24].copy_from_slice(&p.t_pc_ns.to_le_bytes());
    out[24..32].copy_from_slice(&p.t_phone_ns.to_le_bytes());
}

pub fn encode_set_rate(
    seq: u16,
    sent_ts_ns: i64,
    r: &SetRate,
    out: &mut [u8; HEADER_LEN + SET_RATE_PAYLOAD_LEN],
) {
    write_header(out, Kind::SetRate, seq, sent_ts_ns);
    out[16..20].copy_from_slice(&r.rate_hz.to_le_bytes());
    out[20..24].fill(0);
}

pub fn encode_announce(
    seq: u16,
    sent_ts_ns: i64,
    a: &Announce,
    out: &mut [u8; HEADER_LEN + ANNOUNCE_PAYLOAD_LEN],
) {
    write_header(out, Kind::Announce, seq, sent_ts_ns);
    out[16..].fill(0);
    out[16..18].copy_from_slice(&a.port.to_le_bytes());
    // Cut on a character boundary.
    let mut end = a.name.len().min(MAX_NAME_LEN);
    while !a.name.is_char_boundary(end) {
        end -= 1;
    }
    out[18] = end as u8;
    out[19..19 + end].copy_from_slice(&a.name.as_bytes()[..end]);
}

pub fn encode_discover(seq: u16, sent_ts_ns: i64, out: &mut [u8; HEADER_LEN]) {
    write_header(out, Kind::Discover, seq, sent_ts_ns);
}

pub fn encode_pc_status(
    seq: u16,
    sent_ts_ns: i64,
    st: &PcStatus,
    out: &mut [u8; HEADER_LEN + PC_STATUS_PAYLOAD_LEN],
) {
    write_header(out, Kind::PcStatus, seq, sent_ts_ns);
    out[16..20].copy_from_slice(&st.rtt_us.to_le_bytes());
    out[20] = st.mouse_on as u8 | (st.calibrated as u8) << 1;
    out[21] = st.event as u8;
    out[22..24].copy_from_slice(&st.event_seq.to_le_bytes());
}

pub fn encode_phone_status(
    seq: u16,
    sent_ts_ns: i64,
    st: &PhoneStatus,
    out: &mut [u8; HEADER_LEN + PHONE_STATUS_PAYLOAD_LEN],
) {
    write_header(out, Kind::PhoneStatus, seq, sent_ts_ns);
    out[16] = st.battery_pct;
    out[17] = st.charging as u8;
    out[18..20].copy_from_slice(&st.temp_decic.to_le_bytes());
    out[20..24].copy_from_slice(&st.current_ma.to_le_bytes());
    out[24..26].copy_from_slice(&st.measured_hz.to_le_bytes());
    out[26] = st.sensor;
    out[27] = 0;
    out[28..30].copy_from_slice(&st.rate_choice_seq.to_le_bytes());
    out[30..32].copy_from_slice(&st.rate_choice_hz.to_le_bytes());
}

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}

/// Decodes a datagram received by the PC.
pub fn decode(buf: &[u8]) -> Result<Packet, DecodeError> {
    if buf.len() < HEADER_LEN {
        return Err(DecodeError);
    }
    if read_u32_le(buf, 0) != MAGIC || buf[4] != VERSION {
        return Err(DecodeError);
    }
    let kind = Kind::from_u8(buf[5]).ok_or(DecodeError)?;
    let sent_ts_ns = read_i64_le(buf, 8);
    match kind {
        Kind::Sample => {
            if buf.len() < HEADER_LEN + SAMPLE_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::Sample(Sample {
                seq: u16::from_le_bytes(buf[6..8].try_into().unwrap()),
                event_ts_ns: read_i64_le(buf, 16),
                sent_ts_ns,
                quat: [
                    read_f32_le(buf, 24),
                    read_f32_le(buf, 28),
                    read_f32_le(buf, 32),
                    read_f32_le(buf, 36),
                ],
                accuracy: read_f32_le(buf, 40),
            }))
        }
        Kind::Ping => {
            if buf.len() < HEADER_LEN + PING_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::Ping(Ping {
                t_pc_ns: read_i64_le(buf, 16),
            }))
        }
        Kind::Pong => {
            if buf.len() < HEADER_LEN + PONG_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::Pong(Pong {
                t_pc_ns: read_i64_le(buf, 16),
                t_phone_ns: read_i64_le(buf, 24),
            }))
        }
        Kind::SetRate => {
            if buf.len() < HEADER_LEN + SET_RATE_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::SetRate(SetRate {
                rate_hz: read_u32_le(buf, 16),
            }))
        }
        Kind::Discover => Ok(Packet::Discover),
        Kind::Announce => {
            if buf.len() < HEADER_LEN + ANNOUNCE_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            let n = (buf[18] as usize).min(MAX_NAME_LEN);
            Ok(Packet::Announce(Announce {
                port: read_u16_le(buf, 16),
                name: String::from_utf8_lossy(&buf[19..19 + n]).into_owned(),
            }))
        }
        Kind::PcStatus => {
            if buf.len() < HEADER_LEN + PC_STATUS_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::PcStatus(PcStatus {
                rtt_us: read_u32_le(buf, 16),
                mouse_on: buf[20] & 1 != 0,
                calibrated: buf[20] & 2 != 0,
                event: PcEvent::from_u8(buf[21]),
                event_seq: read_u16_le(buf, 22),
            }))
        }
        Kind::PhoneStatus => {
            if buf.len() < HEADER_LEN + PHONE_STATUS_PAYLOAD_LEN {
                return Err(DecodeError);
            }
            Ok(Packet::PhoneStatus(PhoneStatus {
                battery_pct: buf[16],
                charging: buf[17] != 0,
                temp_decic: i16::from_le_bytes(buf[18..20].try_into().unwrap()),
                current_ma: i32::from_le_bytes(buf[20..24].try_into().unwrap()),
                measured_hz: read_u16_le(buf, 24),
                sensor: buf[26],
                rate_choice_seq: read_u16_le(buf, 28),
                rate_choice_hz: read_u16_le(buf, 30),
            }))
        }
    }
}

/// The 48-byte datagram opentrack listens for on UDP port 4242:
/// six little-endian f64, x/y/z in meters and yaw/pitch/roll in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpentrackPose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

pub fn encode_opentrack(p: &OpentrackPose, out: &mut [u8; OPENTRACK_PACKET_LEN]) {
    let vals = [p.x, p.y, p.z, p.yaw, p.pitch, p.roll];
    for (i, v) in vals.iter().enumerate() {
        out[i * 8..(i + 1) * 8].copy_from_slice(&v.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_roundtrip() {
        let s = Sample {
            seq: 7,
            event_ts_ns: 123_456_789,
            sent_ts_ns: 124_000_000,
            quat: [0.1, -0.2, 0.3, 0.9],
            accuracy: 2.0,
        };
        let mut buf = [0u8; HEADER_LEN + SAMPLE_PAYLOAD_LEN];
        encode_sample(&s, &mut buf);
        match decode(&buf).unwrap() {
            Packet::Sample(got) => assert_eq!(got, s),
            other => panic!("wrong kind: {other:?}"),
        }
    }

    #[test]
    fn ping_pong_roundtrip() {
        let mut buf = [0u8; HEADER_LEN + PING_PAYLOAD_LEN];
        encode_ping(1, 999, &Ping { t_pc_ns: 42 }, &mut buf);
        match decode(&buf).unwrap() {
            Packet::Ping(p) => assert_eq!(p.t_pc_ns, 42),
            other => panic!("wrong kind: {other:?}"),
        }

        let mut buf = [0u8; HEADER_LEN + PONG_PAYLOAD_LEN];
        encode_pong(
            2,
            1000,
            &Pong {
                t_pc_ns: 42,
                t_phone_ns: 500,
            },
            &mut buf,
        );
        match decode(&buf).unwrap() {
            Packet::Pong(p) => {
                assert_eq!(p.t_pc_ns, 42);
                assert_eq!(p.t_phone_ns, 500);
            }
            other => panic!("wrong kind: {other:?}"),
        }
    }

    #[test]
    fn set_rate_roundtrip() {
        let mut buf = [0u8; HEADER_LEN + SET_RATE_PAYLOAD_LEN];
        encode_set_rate(3, 77, &SetRate { rate_hz: 100 }, &mut buf);
        match decode(&buf).unwrap() {
            Packet::SetRate(r) => assert_eq!(r.rate_hz, 100),
            other => panic!("wrong kind: {other:?}"),
        }
    }

    #[test]
    fn discovery_and_status_roundtrip() {
        let mut buf = [0u8; HEADER_LEN];
        encode_discover(0, 0, &mut buf);
        assert_eq!(decode(&buf).unwrap(), Packet::Discover);

        let long = "é".repeat(40); // 80 bytes, cut to 30 characters
        let mut buf = [0u8; HEADER_LEN + ANNOUNCE_PAYLOAD_LEN];
        encode_announce(
            0,
            0,
            &Announce {
                port: 5555,
                name: long,
            },
            &mut buf,
        );
        match decode(&buf).unwrap() {
            Packet::Announce(a) => {
                assert_eq!(a.port, 5555);
                assert_eq!(a.name, "é".repeat(30));
            }
            other => panic!("wrong kind: {other:?}"),
        }

        let st = PcStatus {
            rtt_us: 4200,
            mouse_on: true,
            calibrated: false,
            event: PcEvent::Reanchored,
            event_seq: 9,
        };
        let mut buf = [0u8; HEADER_LEN + PC_STATUS_PAYLOAD_LEN];
        encode_pc_status(0, 0, &st, &mut buf);
        assert_eq!(decode(&buf).unwrap(), Packet::PcStatus(st));

        let st = PhoneStatus {
            battery_pct: 14,
            charging: true,
            temp_decic: -55,
            current_ma: -480,
            measured_hz: 241,
            sensor: 2,
            rate_choice_seq: 3,
            rate_choice_hz: 100,
        };
        let mut buf = [0u8; HEADER_LEN + PHONE_STATUS_PAYLOAD_LEN];
        encode_phone_status(0, 0, &st, &mut buf);
        assert_eq!(decode(&buf).unwrap(), Packet::PhoneStatus(st));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[0u8; 4]).is_err());
        let mut buf = [0u8; HEADER_LEN + SAMPLE_PAYLOAD_LEN];
        encode_sample(
            &Sample {
                seq: 0,
                event_ts_ns: 0,
                sent_ts_ns: 0,
                quat: [0.0; 4],
                accuracy: -1.0,
            },
            &mut buf,
        );
        buf[4] = 9;
        assert!(decode(&buf).is_err());
    }

    /// Byte-exact vector shared with the Android encoder (see
    /// docs/PROTOCOL.md): if this test changes, update the Kotlin side too.
    #[test]
    fn sample_golden_bytes() {
        let s = Sample {
            seq: 0x0102,
            event_ts_ns: 0x1122_3344_5566_7788,
            sent_ts_ns: 0x0A0B_0C0D_0E0F_1011,
            quat: [0.0, 0.5, -1.0, 1.0],
            accuracy: 3.0,
        };
        let mut buf = [0u8; HEADER_LEN + SAMPLE_PAYLOAD_LEN];
        encode_sample(&s, &mut buf);
        let expected: [u8; 44] = [
            0x52, 0x47, 0x54, 0x48, // magic "HTGR" little-endian
            0x01, 0x01, // version, kind = sample
            0x02, 0x01, // seq
            0x11, 0x10, 0x0F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A, // sent_ts
            0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, // event_ts
            0x00, 0x00, 0x00, 0x00, // qx 0.0
            0x00, 0x00, 0x00, 0x3F, // qy 0.5
            0x00, 0x00, 0x80, 0xBF, // qz -1.0
            0x00, 0x00, 0x80, 0x3F, // qw 1.0
            0x00, 0x00, 0x40, 0x40, // accuracy 3.0
        ];
        assert_eq!(buf, expected);
    }

    #[test]
    fn opentrack_layout() {
        let p = OpentrackPose {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            yaw: 12.5,
            pitch: -3.25,
            roll: 1.0,
        };
        let mut buf = [0u8; OPENTRACK_PACKET_LEN];
        encode_opentrack(&p, &mut buf);
        assert_eq!(buf.len(), 48);
        let yaw = f64::from_le_bytes(buf[24..32].try_into().unwrap());
        assert_eq!(yaw, 12.5);
    }
}
