use std::io::{BufWriter, Write};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod calibration;
mod pointer;

use hotgirl_core::{ClockSync, ForwardAxis, HeadFrame, Pose, SampleBuffer};
use hotgirl_protocol::{OpentrackPose, Packet, Ping, OPENTRACK_PACKET_LEN, PING_PAYLOAD_LEN};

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
    let state = Arc::new(AppState::new(recorder, epoch));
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
    options.viewport.inner_size = Some((720.0, 640.0).into());
    let result = eframe::run_native(
        "HoTGirl",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(App {
                state: ui_state,
                epoch,
                calibration: calibration::CalibrationUi::default(),
            }))
        }),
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
}

impl AppState {
    fn new(recorder: Option<Recorder>, epoch: Instant) -> Self {
        Self {
            clock_sync: Mutex::new(ClockSync::new()),
            buffer: Mutex::new(SampleBuffer::new(4096)),
            head: Mutex::new(HeadFrame::default()),
            phone_addr: Mutex::new(None),
            pose: Mutex::new(Pose::default()),
            pose_version: AtomicU64::new(0),
            stats: Stats::default(),
            opentrack_enabled: AtomicBool::new(false),
            opentrack_addr: Mutex::new("127.0.0.1:4242".to_string()),
            recorder: Mutex::new(recorder),
            epoch,
            pointer: Mutex::new(pointer::PointerState::default()),
            pointer_flags: pointer::PointerFlags::default(),
        }
    }

    /// Recenters the head frame. Every calibration was made in the old
    /// frame, so they are all forgotten.
    pub fn recenter(&self) {
        self.head.lock().unwrap().recenter();
        self.pointer.lock().unwrap().clear_calibrations();
    }

    /// Forgets the paired phone and everything learned from it.
    fn forget_phone(&self) {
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

struct App {
    state: Arc<AppState>,
    epoch: Instant,
    calibration: calibration::CalibrationUi,
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.calibration.active {
            let stale = self.state.is_stale(&self.epoch);
            self.calibration.show(ctx, &self.state, stale);
            return;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            let state = &self.state;

            ui.heading("HoTGirl – head tracker");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Telefono:");
                let addr = *state.phone_addr.lock().unwrap();
                match addr {
                    Some(addr) => {
                        ui.label(addr.to_string());
                        if state.is_stale(&self.epoch) {
                            ui.colored_label(egui::Color32::YELLOW, "(nessun dato)");
                        }
                        if ui.button("Dimentica telefono").clicked() {
                            state.forget_phone();
                        }
                    }
                    None => {
                        ui.weak("in attesa del primo pacchetto");
                    }
                }
            });

            ui.horizontal(|ui| {
                ui.label("Montaggio:");
                let current = state.head.lock().unwrap().forward();
                let mut selected = current;
                egui::ComboBox::from_id_salt("forward_axis")
                    .selected_text(selected.label())
                    .show_ui(ui, |ui| {
                        for axis in ForwardAxis::ALL {
                            ui.selectable_value(&mut selected, axis, axis.label());
                        }
                    });
                if selected != current {
                    state.head.lock().unwrap().set_forward(selected);
                    state.pointer.lock().unwrap().clear_calibrations();
                }
                if ui.button("Ricentra").clicked() {
                    state.recenter();
                }
            });

            ui.separator();
            ui.strong("Calibrazione e mouse");
            {
                let ps = state.pointer.lock().unwrap();
                let monitors = ps.monitors.clone();
                drop(ps);
                if monitors.is_empty() {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        "Monitor non rilevati (serve kscreen-doctor): il mouse non può funzionare.",
                    );
                }
                ui.horizontal(|ui| {
                    ui.label("Monitor da calibrare:");
                    let sel = self.calibration.monitor.min(monitors.len().saturating_sub(1));
                    let text = monitors
                        .get(sel)
                        .map_or("—".to_string(), |m| m.label(&monitors));
                    egui::ComboBox::from_id_salt("monitor")
                        .selected_text(text)
                        .show_ui(ui, |ui| {
                            for (i, m) in monitors.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.calibration.monitor,
                                    i,
                                    m.label(&monitors),
                                );
                            }
                        });
                    ui.label("pollici:");
                    ui.add(
                        egui::DragValue::new(&mut self.calibration.diagonal_in)
                            .range(10.0..=60.0)
                            .speed(0.5),
                    );
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.calibration.dense_grid, "griglia 4×4 (17 punti)");
                    if ui.button("Calibrazione a schermo intero").clicked() {
                        self.calibration.start(ctx, state);
                    }
                });
                ui.weak("Prima sposta questa finestra sul monitor scelto. Ricentra e il cambio di montaggio cancellano le calibrazioni.");
            }
            {
                let mut ps = state.pointer.lock().unwrap();
                if ps.cals.is_empty() {
                    ui.label("Monitor calibrati: nessuno");
                } else {
                    let list: Vec<String> = ps
                        .cals
                        .iter()
                        .map(|c| {
                            format!(
                                "{} (modello {}, errore RMS {:.1}°)",
                                c.monitor.name,
                                c.calibration.model.label(),
                                c.rms_deg
                            )
                        })
                        .collect();
                    ui.label(format!("Monitor calibrati: {}", list.join(", ")));
                }
                ui.label(if ps.anchor.is_some() {
                    "Adesivo: registrato (Ctrl+Alt+A per riancorare)"
                } else {
                    "Adesivo: non registrato (S nella schermata di calibrazione)"
                });
                ui.horizontal(|ui| {
                    let flags = &state.pointer_flags;
                    let mut on = flags.enabled.load(Ordering::Acquire);
                    if ui
                        .checkbox(&mut on, "Mouse con la testa (Ctrl+Alt+Spazio o Pausa)")
                        .changed()
                    {
                        flags.enabled.store(on, Ordering::Release);
                    }
                    ui.checkbox(&mut ps.pause_on_mouse, "pausa quando usi il mouse");
                });
                ui.horizontal(|ui| {
                    ui.label("Filtro anti-tremolio: minimo");
                    ui.add(
                        egui::DragValue::new(&mut ps.filter_params.min_cutoff)
                            .range(0.05..=10.0)
                            .speed(0.05)
                            .suffix(" Hz"),
                    );
                    ui.label("beta");
                    ui.add(
                        egui::DragValue::new(&mut ps.filter_params.beta)
                            .range(0.0..=0.2)
                            .speed(0.001),
                    );
                });
                ui.label(format!("Mouse: {}", ps.status));
                if !ps.last_message.is_empty() {
                    ui.label(&ps.last_message);
                }
                let flags = &state.pointer_flags;
                ui.weak(format!(
                    "Tasti globali letti da {} tastiere, pausa da {} mouse",
                    flags.keyboards.load(Ordering::Relaxed),
                    flags.mice.load(Ordering::Relaxed)
                ));
            }
            if let Some(path) = &self.calibration.log_path {
                ui.weak(format!("Registro calibrazione: {path}"));
            }
            ui.separator();

            let pose = *state.pose.lock().unwrap();
            egui::Grid::new("pose").num_columns(2).show(ui, |ui| {
                ui.label("Yaw");
                ui.label(format!("{:+7.2}°", pose.yaw_deg));
                ui.end_row();
                ui.label("Pitch");
                ui.label(format!("{:+7.2}°", pose.pitch_deg));
                ui.end_row();
                ui.label("Roll");
                ui.label(format!("{:+7.2}°", pose.roll_deg));
                ui.end_row();
            });

            ui.separator();
            let stats = &state.stats;
            ui.horizontal(|ui| {
                ui.label("Pacchetti validi:");
                ui.label(stats.valid_packets.load(Ordering::Relaxed).to_string());
                ui.label("non validi:");
                ui.label(stats.invalid_packets.load(Ordering::Relaxed).to_string());
                ui.label("da altri mittenti:");
                ui.label(stats.foreign_packets.load(Ordering::Relaxed).to_string());
            });
            ui.horizontal(|ui| {
                ui.label("Campioni:");
                ui.label(stats.samples.load(Ordering::Relaxed).to_string());
                ui.label("fuori ordine scartati:");
                ui.label(stats.late_samples.load(Ordering::Relaxed).to_string());
            });

            let sync = state.clock_sync.lock().unwrap().clone();
            match (sync.offset_ns(), sync.best_rtt_ns()) {
                (Some(offset), Some(rtt)) => {
                    ui.label(format!(
                        "Offset orologi (telefono−PC): {offset} ns, RTT minimo {:.2} ms",
                        rtt as f64 / 1e6
                    ));
                }
                _ => {
                    ui.weak("Offset orologi: in attesa di pong");
                }
            }

            ui.separator();
            ui.horizontal(|ui| {
                let mut enabled = state.opentrack_enabled.load(Ordering::Relaxed);
                if ui.checkbox(&mut enabled, "Invia a opentrack").changed() {
                    state.opentrack_enabled.store(enabled, Ordering::Relaxed);
                }
                let mut addr = state.opentrack_addr.lock().unwrap().clone();
                if ui.text_edit_singleline(&mut addr).changed() {
                    *state.opentrack_addr.lock().unwrap() = addr.clone();
                }
                if addr.parse::<SocketAddr>().is_err() {
                    ui.colored_label(egui::Color32::RED, "indirizzo non valido");
                }
            });

            if let Some(sample) = state.buffer.lock().unwrap().latest() {
                ui.label(format!(
                    "Ultimo campione: event={:+.3} ms  quat=({:+.3}, {:+.3}, {:+.3}, {:+.3})",
                    sample.event_ts_ns as f64 / 1e6,
                    sample.quat[0],
                    sample.quat[1],
                    sample.quat[2],
                    sample.quat[3],
                ));
            }

            ctx.request_repaint_after(Duration::from_millis(33));
        });
    }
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
            Packet::Ping(_) => {}
        }
    }
}

fn ping_loop(socket: Arc<UdpSocket>, state: Arc<AppState>, epoch: Instant) {
    let mut seq: u16 = 0;
    loop {
        let phone = *state.phone_addr.lock().unwrap();
        if let Some(addr) = phone {
            let t_pc = pc_now_ns(&epoch);
            let mut buf = [0u8; hotgirl_protocol::HEADER_LEN + PING_PAYLOAD_LEN];
            hotgirl_protocol::encode_ping(seq, t_pc, &Ping { t_pc_ns: t_pc }, &mut buf);
            let _ = socket.send_to(&buf, addr);
            seq = seq.wrapping_add(1);
        }
        thread::sleep(Duration::from_millis(200));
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
