use std::io::{BufWriter, Write};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod calibration;
mod cursor;
mod hotkeys;
mod i18n;
mod persist;
mod pointer;
mod theme;
mod ui;

use hotgirl_core::{ClockSync, HeadFrame, Pose, SampleBuffer};
use hotgirl_protocol::{
    Announce, OpentrackPose, Packet, PcEvent, PcStatus, PhoneStatus, Ping, SetRate,
    ANNOUNCE_PAYLOAD_LEN, HEADER_LEN, OPENTRACK_PACKET_LEN, PC_STATUS_PAYLOAD_LEN,
    PING_PAYLOAD_LEN, SET_RATE_PAYLOAD_LEN,
};

/// After this long without samples the phone counts as disconnected and
/// nothing is sent to opentrack.
const STALE_AFTER: Duration = Duration::from_millis(250);
/// How often the CSV recording is flushed to disk.
const FLUSH_EVERY: Duration = Duration::from_secs(1);

type Recorder = BufWriter<std::fs::File>;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let listen_port: u16 = match args.get(1).map(|s| s.parse()) {
        None => 5555,
        Some(Ok(port)) => port,
        Some(Err(_)) => {
            eprintln!("uso: hotgirl-app [porta=5555] [registrazione.csv]");
            std::process::exit(2);
        }
    };

    let recorder = match args.get(2) {
        None => None,
        Some(path) => match std::fs::File::create(path) {
            Ok(file) => {
                let mut writer = BufWriter::new(file);
                if let Err(e) = writeln!(writer, "recv_ns,event_ns,seq,qx,qy,qz,qw,accuracy") {
                    eprintln!("impossibile scrivere {path}: {e}");
                    std::process::exit(1);
                }
                Some(writer)
            }
            Err(e) => {
                eprintln!("impossibile creare {path}: {e}");
                std::process::exit(1);
            }
        },
    };

    let socket = match UdpSocket::bind(("0.0.0.0", listen_port)) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("impossibile ascoltare sulla porta UDP {listen_port}: {e}");
            std::process::exit(1);
        }
    };

    let epoch = Instant::now();
    let config = persist::load_config();
    config.apply_globals();
    let state = Arc::new(AppState::new(recorder, epoch, config, listen_port));
    if let Some(msg) = persist::restore(&state) {
        eprintln!("{msg}");
        if state.config.lock().unwrap().mouse_on_at_start {
            state.pointer_flags.enabled.store(true, Ordering::Release);
        }
        state.pointer.lock().unwrap().last_message = msg;
    }
    pointer::start(Arc::clone(&state));

    let rx_state = Arc::clone(&state);
    let rx_socket = Arc::clone(&socket);
    thread::spawn(move || receive_loop(rx_socket, rx_state, epoch));

    let tx_state = Arc::clone(&state);
    let tx_socket = Arc::clone(&socket);
    thread::spawn(move || ping_loop(tx_socket, tx_state, epoch));

    let ot_state = Arc::clone(&state);
    thread::spawn(move || opentrack_loop(ot_state, epoch));

    let ui_state = Arc::clone(&state);
    let mut options = eframe::NativeOptions::default();
    options.viewport.inner_size = Some((1000.0, 720.0).into());
    options.viewport.min_inner_size = Some((820.0, 560.0).into());
    let result = eframe::run_native(
        "HoTGirl",
        options,
        Box::new(move |_cc| Ok(Box::new(ui::App::new(ui_state)))),
    );

    // The receive thread is still running: flush here so the tail of the
    // recording is not lost when the window closes.
    if let Some(writer) = state.recorder.lock().unwrap().as_mut() {
        let _ = writer.flush();
    }
    result
}

pub struct AppState {
    pub clock_sync: Mutex<ClockSync>,
    pub buffer: Mutex<SampleBuffer>,
    pub head: Mutex<HeadFrame>,
    /// The phone we listen to. Set by the first valid packet, then only
    /// packets from the same IP are accepted until "Dimentica telefono".
    pub phone_addr: Mutex<Option<SocketAddr>>,
    pub pose: Mutex<Pose>,
    /// Incremented each time `pose` is updated from a new sample.
    pub pose_version: AtomicU64,
    pub stats: Stats,
    pub opentrack_enabled: AtomicBool,
    pub opentrack_addr: Mutex<String>,
    pub recorder: Mutex<Option<Recorder>>,
    /// Start of the program, the time base of `stats.last_sample_ms`.
    pub epoch: Instant,
    /// Head-controlled mouse: calibrated monitors and re-anchoring.
    pub pointer: Mutex<pointer::PointerState>,
    pub pointer_flags: pointer::PointerFlags,
    /// Options and hotkeys, saved in the configuration file.
    pub config: Mutex<persist::Config>,
    /// Action whose next key combination is being recorded.
    pub hotkey_capture: Mutex<Option<hotkeys::Action>>,
    /// Latest battery and sensor report of the phone, and when it came.
    pub phone_status: Mutex<Option<(Instant, PhoneStatus)>>,
    /// Last phone rate choice adopted (its counter).
    rate_choice_seq: Mutex<u16>,
    /// Latest event for the phone's vibration, and its counter.
    pub pc_event: Mutex<(PcEvent, u16)>,
    /// Name the phone shows for this PC.
    pub pc_name: String,
    pub listen_port: u16,
}

impl AppState {
    fn new(
        recorder: Option<Recorder>,
        epoch: Instant,
        config: persist::Config,
        listen_port: u16,
    ) -> Self {
        Self {
            clock_sync: Mutex::new(ClockSync::new()),
            buffer: Mutex::new(SampleBuffer::new(4096)),
            head: Mutex::new(HeadFrame::default()),
            phone_addr: Mutex::new(None),
            pose: Mutex::new(Pose::default()),
            pose_version: AtomicU64::new(0),
            stats: Stats::default(),
            opentrack_enabled: AtomicBool::new(false),
            opentrack_addr: Mutex::new(config.opentrack_addr.clone()),
            recorder: Mutex::new(recorder),
            epoch,
            pointer: Mutex::new(pointer::PointerState::default()),
            pointer_flags: pointer::PointerFlags::default(),
            config: Mutex::new(config),
            hotkey_capture: Mutex::new(None),
            phone_status: Mutex::new(None),
            rate_choice_seq: Mutex::new(0),
            pc_event: Mutex::new((PcEvent::None, 0)),
            pc_name: pc_name(),
            listen_port,
        }
    }

    /// Tells the phone something happened, for its vibration feedback.
    pub fn push_event(&self, event: PcEvent) {
        let mut e = self.pc_event.lock().unwrap();
        *e = (event, e.1.wrapping_add(1));
    }

    /// The phone report, if recent.
    pub fn phone_status(&self) -> Option<PhoneStatus> {
        self.phone_status
            .lock()
            .unwrap()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(5))
            .map(|(_, s)| s)
    }

    /// Recenters the head frame. Every calibration was made in the old
    /// frame, so they are all forgotten.
    pub fn recenter(&self) {
        self.head.lock().unwrap().recenter();
        self.pointer.lock().unwrap().clear_calibrations();
    }

    /// Forgets the paired phone and everything learned from it.
    pub fn forget_phone(&self) {
        *self.phone_addr.lock().unwrap() = None;
        *self.clock_sync.lock().unwrap() = ClockSync::new();
        self.buffer.lock().unwrap().clear();
        self.recenter();
    }

    pub fn is_stale(&self, epoch: &Instant) -> bool {
        let last = self.stats.last_sample_ms.load(Ordering::Relaxed);
        last == 0 || epoch.elapsed().as_millis() as u64 > last + STALE_AFTER.as_millis() as u64
    }
}

#[derive(Default)]
pub struct Stats {
    pub valid_packets: AtomicU64,
    pub invalid_packets: AtomicU64,
    /// Valid packets from an address other than the paired phone.
    pub foreign_packets: AtomicU64,
    pub samples: AtomicU64,
    /// Samples dropped because older than the latest one (late datagrams).
    pub late_samples: AtomicU64,
    /// Milliseconds since start at the last accepted sample, 0 = never.
    pub last_sample_ms: AtomicU64,
}

/// The host name, shown by the phone.
fn pc_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "PC".into())
}

fn pc_now_ns(epoch: &Instant) -> i64 {
    epoch.elapsed().as_nanos() as i64
}

fn receive_loop(socket: Arc<UdpSocket>, state: Arc<AppState>, epoch: Instant) {
    let mut buf = [0u8; 1500];
    let mut last_flush = Instant::now();
    loop {
        let (len, addr) = match socket.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("recv_from: {e}");
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        let packet = match hotgirl_protocol::decode(&buf[..len]) {
            Ok(p) => p,
            Err(_) => {
                state.stats.invalid_packets.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };

        // Any phone may look for PCs: answer without pairing.
        if matches!(packet, Packet::Discover) {
            let mut out = [0u8; HEADER_LEN + ANNOUNCE_PAYLOAD_LEN];
            let a = Announce {
                port: state.listen_port,
                name: state.pc_name.clone(),
            };
            hotgirl_protocol::encode_announce(0, pc_now_ns(&epoch), &a, &mut out);
            let _ = socket.send_to(&out, addr);
            continue;
        }

        {
            let mut phone = state.phone_addr.lock().unwrap();
            match *phone {
                // Pair by IP only: restarting the Android service opens a new
                // socket with a new source port.
                Some(paired) if paired.ip() != addr.ip() => {
                    state.stats.foreign_packets.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                _ => *phone = Some(addr),
            }
        }
        state.stats.valid_packets.fetch_add(1, Ordering::Relaxed);

        match packet {
            Packet::Sample(sample) => {
                state.stats.samples.fetch_add(1, Ordering::Relaxed);
                if !state.buffer.lock().unwrap().push(sample) {
                    state.stats.late_samples.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let pose = state.head.lock().unwrap().pose(sample.quat);
                *state.pose.lock().unwrap() = pose;
                state.pose_version.fetch_add(1, Ordering::Release);
                state
                    .stats
                    .last_sample_ms
                    .store(epoch.elapsed().as_millis().max(1) as u64, Ordering::Relaxed);

                if let Some(writer) = state.recorder.lock().unwrap().as_mut() {
                    let recv_ns = pc_now_ns(&epoch);
                    let offset = state.clock_sync.lock().unwrap().offset_ns().unwrap_or(0);
                    let event_pc = sample.event_ts_ns - offset;
                    let q = sample.quat;
                    let _ = writeln!(
                        writer,
                        "{recv_ns},{event_pc},{},{},{},{},{},{}",
                        sample.seq, q[0], q[1], q[2], q[3], sample.accuracy
                    );
                    if last_flush.elapsed() >= FLUSH_EVERY {
                        let _ = writer.flush();
                        last_flush = Instant::now();
                    }
                }
            }
            Packet::Pong(pong) => {
                let now = pc_now_ns(&epoch);
                state.clock_sync.lock().unwrap().on_pong(&pong, now);
            }
            Packet::PhoneStatus(st) => {
                *state.phone_status.lock().unwrap() = Some((Instant::now(), st));
                let mut seen = state.rate_choice_seq.lock().unwrap();
                if st.rate_choice_seq != 0 && st.rate_choice_seq != *seen {
                    *seen = st.rate_choice_seq;
                    state.config.lock().unwrap().sample_rate_hz = st.rate_choice_hz as u32;
                    state.pointer_flags.dirty.store(true, Ordering::Release);
                }
            }
            Packet::Ping(_)
            | Packet::SetRate(_)
            | Packet::Discover
            | Packet::Announce(_)
            | Packet::PcStatus(_) => {}
        }
    }
}

fn ping_loop(socket: Arc<UdpSocket>, state: Arc<AppState>, epoch: Instant) {
    let mut seq: u16 = 0;
    let mut mouse_was = state.pointer_flags.enabled.load(Ordering::Acquire);
    loop {
        let mouse_on = state.pointer_flags.enabled.load(Ordering::Acquire);
        if mouse_on != mouse_was {
            mouse_was = mouse_on;
            state.push_event(if mouse_on {
                PcEvent::MouseOn
            } else {
                PcEvent::MouseOff
            });
        }
        let phone = *state.phone_addr.lock().unwrap();
        if let Some(addr) = phone {
            let t_pc = pc_now_ns(&epoch);
            let mut buf = [0u8; hotgirl_protocol::HEADER_LEN + PING_PAYLOAD_LEN];
            hotgirl_protocol::encode_ping(seq, t_pc, &Ping { t_pc_ns: t_pc }, &mut buf);
            let _ = socket.send_to(&buf, addr);
            seq = seq.wrapping_add(1);
            let (event, event_seq) = *state.pc_event.lock().unwrap();
            let st = PcStatus {
                rtt_us: state
                    .clock_sync
                    .lock()
                    .unwrap()
                    .best_rtt_ns()
                    .map_or(0, |n| (n / 1000).clamp(1, u32::MAX as u64) as u32),
                mouse_on,
                calibrated: !state.pointer.lock().unwrap().cals.is_empty(),
                event,
                event_seq,
            };
            let mut out = [0u8; HEADER_LEN + PC_STATUS_PAYLOAD_LEN];
            hotgirl_protocol::encode_pc_status(seq, t_pc, &st, &mut out);
            let _ = socket.send_to(&out, addr);
            // Repeated about once a second: the phone acts only on a change.
            if seq.is_multiple_of(10) {
                let rate_hz = state.config.lock().unwrap().sample_rate_hz;
                let mut buf = [0u8; hotgirl_protocol::HEADER_LEN + SET_RATE_PAYLOAD_LEN];
                hotgirl_protocol::encode_set_rate(seq, t_pc, &SetRate { rate_hz }, &mut buf);
                let _ = socket.send_to(&buf, addr);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Sends each new pose to opentrack once, and nothing while the phone is
/// silent, so opentrack does not keep a frozen head.
fn opentrack_loop(state: Arc<AppState>, epoch: Instant) {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("opentrack: impossibile creare il socket: {e}");
            return;
        }
    };
    let mut sent_version = 0u64;
    let mut addr_text = String::new();
    let mut target: Option<SocketAddr> = None;
    loop {
        thread::sleep(Duration::from_millis(2));
        if !state.opentrack_enabled.load(Ordering::Relaxed) || state.is_stale(&epoch) {
            continue;
        }
        let version = state.pose_version.load(Ordering::Acquire);
        if version == sent_version {
            continue;
        }
        sent_version = version;

        {
            let current = state.opentrack_addr.lock().unwrap();
            if *current != addr_text {
                addr_text = current.clone();
                target = addr_text.parse().ok();
            }
        }
        let Some(target) = target else { continue };

        let pose = *state.pose.lock().unwrap();
        let ot = OpentrackPose {
            x: pose.x,
            y: pose.y,
            z: pose.z,
            yaw: pose.yaw_deg,
            pitch: pose.pitch_deg,
            roll: pose.roll_deg,
        };
        let mut buf = [0u8; OPENTRACK_PACKET_LEN];
        hotgirl_protocol::encode_opentrack(&ot, &mut buf);
        let _ = socket.send_to(&buf, target);
    }
}
