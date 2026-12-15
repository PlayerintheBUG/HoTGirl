//! Main window: navigation on the left, one page per topic, status chips on
//! top. The full-screen calibration is drawn by [`crate::calibration`].

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke,
    TextStyle, Vec2,
};
use hotgirl_core::ForwardAxis;

use crate::calibration::CalibrationUi;
use crate::hotkeys::{self, Action};
use crate::persist::{self, Config};
use crate::pointer::run_action;
use crate::AppState;

// Palette.
const BG: Color32 = Color32::from_rgb(0x12, 0x14, 0x19);
const PANEL: Color32 = Color32::from_rgb(0x17, 0x1a, 0x21);
const CARD: Color32 = Color32::from_rgb(0x1e, 0x22, 0x2b);
const CARD_EDGE: Color32 = Color32::from_rgb(0x2a, 0x2f, 0x3a);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xee);
const MUTED: Color32 = Color32::from_rgb(0x8b, 0x92, 0xa3);
const ACCENT: Color32 = Color32::from_rgb(0x00, 0xc8, 0xe6);
const ACCENT_DIM: Color32 = Color32::from_rgb(0x0b, 0x4a, 0x56);
const GOOD: Color32 = Color32::from_rgb(0x3d, 0xd6, 0x8c);
const WARN: Color32 = Color32::from_rgb(0xf5, 0xb7, 0x3b);
const BAD: Color32 = Color32::from_rgb(0xf2, 0x5f, 0x5c);

/// Buttons need time to move the eyes from the button to the sticker.
const BUTTON_DELAY: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Calibration,
    Hotkeys,
    Options,
    Diagnostics,
}

impl Page {
    const ALL: [Page; 5] = [
        Page::Overview,
        Page::Calibration,
        Page::Hotkeys,
        Page::Options,
        Page::Diagnostics,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Overview => "Panoramica",
            Page::Calibration => "Calibrazione",
            Page::Hotkeys => "Tasti rapidi",
            Page::Options => "Opzioni",
            Page::Diagnostics => "Diagnostica",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Overview => "🏠",
            Page::Calibration => "🎯",
            Page::Hotkeys => "⌨",
            Page::Options => "⚙",
            Page::Diagnostics => "☰",
        }
    }
}

pub struct App {
    pub state: Arc<AppState>,
    pub calibration: CalibrationUi,
    page: Page,
    styled: bool,
    rate: (Instant, u64, f64),
    /// An action started from a button, run after [`BUTTON_DELAY`].
    delayed: Option<(Instant, Action)>,
}

impl App {
    pub fn new(state: Arc<AppState>) -> Self {
        let samples = state.stats.samples.load(Ordering::Relaxed);
        Self {
            state,
            calibration: CalibrationUi::default(),
            page: Page::Overview,
            styled: false,
            rate: (Instant::now(), samples, 0.0),
            delayed: None,
        }
    }

    fn sample_rate(&mut self) -> f64 {
        let (t, n, hz) = self.rate;
        if t.elapsed() >= Duration::from_secs(1) {
            let now = self.state.stats.samples.load(Ordering::Relaxed);
            let hz = (now - n) as f64 / t.elapsed().as_secs_f64();
            self.rate = (Instant::now(), now, hz);
            return hz;
        }
        hz
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(0x0e, 0x10, 0x14);
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    let r = Rounding::same(8.0);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_EDGE);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2a, 0x30, 0x3c);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x2a, 0x30, 0x3c);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x35, 0x3c, 0x4a);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x35, 0x3c, 0x4a);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    v.widgets.active.bg_fill = ACCENT_DIM;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(10.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(24.0));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.0));
    });
}

/// A rounded panel with a title.
fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_EDGE))
        .rounding(12.0)
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(17.0).strong().color(TEXT));
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// A small colored status pill.
fn chip(ui: &mut egui::Ui, color: Color32, text: &str) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
        .rounding(20.0)
        .inner_margin(egui::Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, p) = ui.allocate_painter(Vec2::splat(8.0), Sense::hover());
                p.circle_filled(r.rect.center(), 4.0, color);
                ui.label(RichText::new(text).size(13.5).color(TEXT));
            });
        });
}

fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32, width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(16.0)
                .strong()
                .color(Color32::BLACK),
        )
        .fill(color)
        .rounding(10.0)
        .min_size(Vec2::new(width, 40.0)),
    )
}

fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(13.0).color(MUTED));
}

fn binding_text(cfg: &Config, action: Action) -> Option<String> {
    cfg.hotkeys
        .iter()
        .find(|e| e.action == action)
        .and_then(|e| e.bindings.first())
        .map(|b| b.display())
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.styled {
            setup_style(ctx);
            self.styled = true;
        }
        if let Some((t, action)) = self.delayed {
            if t.elapsed() >= BUTTON_DELAY {
                run_action(&self.state, action);
                self.delayed = None;
            }
        }
        let state = Arc::clone(&self.state);
        if self.calibration.active {
            let stale = state.is_stale(&state.epoch);
            self.calibration.show(ctx, &state, stale);
            return;
        }

        // Edits to the configuration go through a copy, saved when changed.
        let original = state.config.lock().unwrap().clone();
        let mut cfg = original.clone();
        let hz = self.sample_rate();

        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0)),
            )
            .show(ctx, |ui| self.top_bar(ui, hz));

        egui::SidePanel::left("nav")
            .exact_width(190.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(12.0, 16.0)),
            )
            .show(ctx, |ui| {
                for page in Page::ALL {
                    let selected = self.page == page;
                    let text = RichText::new(format!("{}  {}", page.icon(), page.label()))
                        .size(16.0)
                        .color(if selected { ACCENT } else { TEXT });
                    let b = egui::Button::new(text)
                        .fill(if selected {
                            ACCENT_DIM.gamma_multiply(0.6)
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .rounding(8.0)
                        .min_size(Vec2::new(166.0, 38.0));
                    if ui.add(b).clicked() {
                        self.page = page;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    hint(ui, "HoTGirl · head tracker");
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(18.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                    Page::Overview => self.page_overview(ui, &mut cfg),
                    Page::Calibration => self.page_calibration(ui, ctx, &mut cfg),
                    Page::Hotkeys => self.page_hotkeys(ui, &mut cfg),
                    Page::Options => self.page_options(ui, &mut cfg),
                    Page::Diagnostics => self.page_diagnostics(ui, hz),
                });
            });

        if cfg != original {
            let mut live = state.config.lock().unwrap();
            // Keep bindings recorded meanwhile by the input threads.
            if live.hotkeys != original.hotkeys && cfg.hotkeys == original.hotkeys {
                cfg.hotkeys = live.hotkeys.clone();
            }
            *state.opentrack_addr.lock().unwrap() = cfg.opentrack_addr.clone();
            *live = cfg;
            drop(live);
            state.pointer_flags.dirty.store(true, Ordering::Release);
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui, hz: f64) {
        let state = &self.state;
        ui.horizontal(|ui| {
            ui.label(RichText::new("HoTGirl").size(24.0).strong().color(TEXT));
            ui.label(RichText::new("head tracker").size(15.0).color(MUTED));
            ui.add_space(16.0);
            let stale = state.is_stale(&state.epoch);
            let phone = state.phone_addr.lock().unwrap().is_some();
            if !phone {
                chip(ui, BAD, "Telefono non collegato");
            } else if stale {
                chip(ui, WARN, "Telefono: nessun dato");
            } else {
                chip(ui, GOOD, &format!("Telefono · {hz:.0} Hz"));
            }
            let on = state.pointer_flags.enabled.load(Ordering::Acquire);
            chip(
                ui,
                if on { ACCENT } else { MUTED },
                if on { "Mouse attivo" } else { "Mouse spento" },
            );
            let ps = state.pointer.lock().unwrap();
            let (n, total) = (ps.cals.len(), ps.monitors.len());
            chip(
                ui,
                if n == 0 {
                    BAD
                } else if n < total {
                    WARN
                } else {
                    GOOD
                },
                &format!("{n}/{total} monitor calibrati"),
            );
            chip(
                ui,
                if ps.anchor.is_some() { GOOD } else { MUTED },
                if ps.anchor.is_some() {
                    "Adesivo registrato"
                } else {
                    "Adesivo mancante"
                },
            );
        });
    }

    /// Big on/off control.
    fn mouse_toggle(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let flags = &self.state.pointer_flags;
        let on = flags.enabled.load(Ordering::Acquire);
        let clicked = if on {
            primary_button(
                ui,
                "●  Mouse con la testa ATTIVO",
                ACCENT,
                ui.available_width(),
            )
            .clicked()
        } else {
            ui.add(
                egui::Button::new(
                    RichText::new("○  Mouse con la testa spento: clicca per attivare")
                        .size(16.0)
                        .color(TEXT),
                )
                .fill(Color32::from_rgb(0x2a, 0x30, 0x3c))
                .stroke(Stroke::new(1.0, Color32::from_rgb(0x44, 0x4b, 0x5a)))
                .rounding(10.0)
                .min_size(Vec2::new(ui.available_width(), 40.0)),
            )
            .clicked()
        };
        if clicked {
            run_action(&self.state, Action::ToggleMouse);
        }
        if let Some(k) = binding_text(cfg, Action::ToggleMouse) {
            hint(ui, format!("Da qualunque finestra: {k}"));
        }
    }

    fn page_overview(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        card(ui, "Mouse", |ui| {
            self.mouse_toggle(ui, cfg);
            let ps = self.state.pointer.lock().unwrap();
            ui.label(format!("Stato: {}", ps.status));
            if !ps.last_message.is_empty() {
                ui.label(RichText::new(&ps.last_message).color(ACCENT));
            }
        });
        ui.add_space(10.0);
        card(ui, "Desktop", |ui| {
            let sel = self.calibration.monitor;
            if let Some(i) = self.desktop_map(ui, Some(sel), false) {
                self.calibration.monitor = i;
            }
        });
        ui.add_space(10.0);
        ui.columns(2, |cols| {
            card(&mut cols[0], "Testa", |ui| self.pose_view(ui));
            card(&mut cols[1], "Azioni rapide", |ui| {
                let delayed = self.delayed.map(|d| d.1);
                for (action, text) in [
                    (Action::Reanchor, "Riancora sull'adesivo"),
                    (Action::SetSticker, "Registra l'adesivo"),
                ] {
                    let label = if delayed == Some(action) {
                        "Ora punta l'adesivo…".to_string()
                    } else {
                        text.to_string()
                    };
                    let b = egui::Button::new(label).min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add(b).clicked() {
                        self.delayed = Some((Instant::now(), action));
                    }
                }
                hint(
                    ui,
                    format!(
                        "Dopo il clic hai {:.1} s per puntare l'adesivo. Coi tasti rapidi: {} e {}.",
                        BUTTON_DELAY.as_secs_f32(),
                        binding_text(cfg, Action::Reanchor).unwrap_or("—".into()),
                        binding_text(cfg, Action::SetSticker).unwrap_or("—".into())
                    ),
                );
                ui.add_space(4.0);
                ui.checkbox(&mut cfg.filter_enabled, "Filtro anti-tremolio");
                ui.checkbox(&mut cfg.pause_on_mouse, "Pausa quando usi il mouse vero");
            });
        });
    }

    /// Draws the monitors to scale. Returns the index of a clicked monitor.
    fn desktop_map(&self, ui: &mut egui::Ui, selected: Option<usize>, pick: bool) -> Option<usize> {
        let ps = self.state.pointer.lock().unwrap();
        let monitors = ps.monitors.clone();
        if monitors.is_empty() {
            ui.colored_label(
                WARN,
                "Monitor non rilevati: serve kscreen-doctor (KDE Plasma).",
            );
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
        let width = ui.available_width();
        let scale = (width as f64 / (x1 - x0)).min(170.0 / (y1 - y0));
        let size = Vec2::new(width, ((y1 - y0) * scale) as f32 + 4.0);
        let (resp, painter) = ui.allocate_painter(size, Sense::click());
        let off = resp.rect.min + Vec2::new(((width as f64 - (x1 - x0) * scale) / 2.0) as f32, 2.0);
        let to =
            |x: f64, y: f64| off + Vec2::new(((x - x0) * scale) as f32, ((y - y0) * scale) as f32);
        let mut clicked = None;
        for (i, m) in monitors.iter().enumerate() {
            let r = Rect::from_min_max(to(m.x, m.y), to(m.x + m.w, m.y + m.h)).shrink(4.0);
            let cal = ps.cals.iter().find(|c| c.monitor.name == m.name);
            let is_sel = pick && selected == Some(i);
            let fill = if cal.is_some() {
                ACCENT_DIM.gamma_multiply(0.7)
            } else {
                CARD_EDGE
            };
            painter.rect_filled(r, 10.0, fill);
            let stroke = if is_sel {
                Stroke::new(3.0, ACCENT)
            } else if resp.hovered() && pick && r.contains(resp.hover_pos().unwrap_or_default()) {
                Stroke::new(2.0, MUTED)
            } else {
                Stroke::new(1.0, Color32::from_rgb(0x44, 0x4b, 0x5a))
            };
            painter.rect_stroke(r, 10.0, stroke);
            // Bezel sticker mark.
            painter.circle_filled(
                Pos2::new(r.center().x, r.min.y + 1.0),
                3.5,
                if ps.anchor.is_some() { GOOD } else { MUTED },
            );
            painter.text(
                r.center() - Vec2::new(0.0, 12.0),
                Align2::CENTER_CENTER,
                &m.name,
                FontId::proportional(16.0),
                TEXT,
            );
            let sub = match cal {
                Some(c) => format!("calibrato · {:.1}°", c.rms_deg),
                None => "da calibrare".into(),
            };
            painter.text(
                r.center() + Vec2::new(0.0, 12.0),
                Align2::CENTER_CENTER,
                sub,
                FontId::proportional(13.0),
                if cal.is_some() { ACCENT } else { MUTED },
            );
            if resp.clicked() && r.contains(resp.interact_pointer_pos().unwrap_or_default()) {
                clicked = Some(i);
            }
        }
        if let Some(p) = ps.last_point {
            if self.state.pointer_flags.enabled.load(Ordering::Acquire) {
                painter.circle_stroke(to(p[0], p[1]), 6.0, Stroke::new(2.5, ACCENT));
            }
        }
        if pick {
            clicked
        } else {
            None
        }
    }

    fn pose_view(&self, ui: &mut egui::Ui) {
        let pose = *self.state.pose.lock().unwrap();
        ui.horizontal(|ui| {
            let (resp, p) = ui.allocate_painter(Vec2::splat(130.0), Sense::hover());
            let c = resp.rect.center();
            let rad = 60.0;
            p.circle_filled(c, rad, Color32::from_rgb(0x14, 0x17, 0x1d));
            p.circle_stroke(c, rad, Stroke::new(1.0, CARD_EDGE));
            p.circle_stroke(c, rad / 2.0, Stroke::new(1.0, CARD_EDGE));
            p.line_segment(
                [c - Vec2::new(rad, 0.0), c + Vec2::new(rad, 0.0)],
                Stroke::new(1.0, CARD_EDGE),
            );
            p.line_segment(
                [c - Vec2::new(0.0, rad), c + Vec2::new(0.0, rad)],
                Stroke::new(1.0, CARD_EDGE),
            );
            // ±45° to the edge; yaw left = left, pitch up = up.
            let k = rad / 45.0;
            let dot = c + Vec2::new(
                (-pose.yaw_deg as f32 * k).clamp(-rad, rad),
                (-pose.pitch_deg as f32 * k).clamp(-rad, rad),
            );
            let roll = (pose.roll_deg as f32).to_radians();
            let d = Vec2::new(roll.cos(), -roll.sin()) * 14.0;
            p.line_segment([dot - d, dot + d], Stroke::new(2.0, ACCENT));
            p.circle_filled(dot, 5.0, ACCENT);
            ui.vertical(|ui| {
                for (name, v) in [
                    ("Yaw", pose.yaw_deg),
                    ("Pitch", pose.pitch_deg),
                    ("Roll", pose.roll_deg),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).color(MUTED));
                        ui.label(
                            RichText::new(format!("{:+7.1}°", v + 0.0))
                                .monospace()
                                .size(16.0),
                        );
                    });
                }
            });
        });
    }

    fn page_calibration(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, cfg: &mut Config) {
        card(ui, "1 · Scegli il monitor", |ui| {
            hint(
                ui,
                "Clicca il monitor da calibrare, poi sposta questa finestra su quel monitor.",
            );
            if let Some(i) = self.desktop_map(ui, Some(self.calibration.monitor), true) {
                self.calibration.monitor = i;
            }
            ui.horizontal(|ui| {
                ui.label("Diagonale");
                ui.add(
                    egui::DragValue::new(&mut cfg.diagonal_in)
                        .range(10.0..=60.0)
                        .speed(0.5)
                        .suffix(" pollici"),
                );
                ui.add_space(12.0);
                ui.checkbox(&mut cfg.dense_grid, "Griglia 4×4 (17 punti, più precisa)");
            });
        });
        ui.add_space(10.0);
        card(ui, "2 · Calibra", |ui| {
            let ps = self.state.pointer.lock().unwrap();
            let name = ps
                .monitors
                .get(self.calibration.monitor)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            let others = ps.cals.iter().any(|c| c.monitor.name != name);
            drop(ps);
            if others {
                hint(ui, "Altri monitor sono già calibrati: questo userà lo stesso riferimento (niente ricentra).");
            } else {
                hint(
                    ui,
                    "È il primo monitor: il punto centrale fa anche da ricentra.",
                );
            }
            if primary_button(
                ui,
                &format!("Avvia la calibrazione di {name}"),
                ACCENT,
                ui.available_width(),
            )
            .clicked()
            {
                self.calibration.start(ctx, &self.state);
            }
            hint(ui, "Punta il naso su ogni bersaglio e premi Spazio. Alla fine: S registra l'adesivo, T test, D deriva, Esc esce.");
        });
        ui.add_space(10.0);
        card(ui, "Monitor calibrati", |ui| {
            let mut ps = self.state.pointer.lock().unwrap();
            if ps.cals.is_empty() {
                hint(ui, "Nessuno.");
            }
            let mut remove = None;
            for (i, c) in ps.cals.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&c.monitor.name).strong());
                    ui.label(format!("modello {}", c.calibration.model.label()));
                    ui.label(RichText::new(format!("errore RMS {:.1}°", c.rms_deg)).color(ACCENT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Elimina").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                ps.cals.remove(i);
                ps.current = None;
                if ps.cals.is_empty() {
                    ps.anchor = None;
                }
                self.state
                    .pointer_flags
                    .dirty
                    .store(true, Ordering::Release);
            }
            if !ps.cals.is_empty() {
                ui.add_space(4.0);
                if ui.button("Cancella tutte le calibrazioni").clicked() {
                    ps.clear_calibrations();
                    self.state
                        .pointer_flags
                        .dirty
                        .store(true, Ordering::Release);
                }
            }
            if let Some(path) = &self.calibration.log_path {
                hint(ui, format!("Registro dell'ultima calibrazione: {path}"));
            }
        });
    }

    fn page_hotkeys(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        let capturing = *self.state.hotkey_capture.lock().unwrap();
        card(ui, "Tasti rapidi globali", |ui| {
            hint(ui, "Funzionano da qualunque finestra. Clicca + e premi la nuova combinazione (Esc annulla).");
            ui.add_space(6.0);
            let mut cancel_capture = false;
            for entry in cfg.hotkeys.iter_mut() {
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x19, 0x1d, 0x25))
                    .rounding(10.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(entry.action.label()).strong());
                                hint(ui, entry.action.help());
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if capturing == Some(entry.action) {
                                    if ui.button("Annulla").clicked() {
                                        cancel_capture = true;
                                    }
                                    ui.label(RichText::new("Premi la combinazione…").color(ACCENT));
                                } else if ui
                                    .button("+")
                                    .on_hover_text("Aggiungi una combinazione")
                                    .clicked()
                                {
                                    *self.state.hotkey_capture.lock().unwrap() = Some(entry.action);
                                }
                                let mut remove = None;
                                for (i, b) in entry.bindings.iter().enumerate().rev() {
                                    let t =
                                        RichText::new(format!("{}  ×", b.display())).monospace();
                                    if ui
                                        .add(egui::Button::new(t).fill(ACCENT_DIM))
                                        .on_hover_text("Clicca per rimuovere")
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                }
                                if let Some(i) = remove {
                                    entry.bindings.remove(i);
                                }
                                if entry.bindings.is_empty() && capturing != Some(entry.action) {
                                    ui.label(RichText::new("nessun tasto").color(MUTED));
                                }
                            });
                        });
                    });
                ui.add_space(4.0);
            }
            if cancel_capture {
                *self.state.hotkey_capture.lock().unwrap() = None;
            }
            ui.add_space(6.0);
            if ui.button("Ripristina i tasti predefiniti").clicked() {
                cfg.hotkeys = hotkeys::defaults();
            }
            let f = &self.state.pointer_flags;
            hint(
                ui,
                format!(
                    "Letti da {} tastiere. Se un tasto non risponde, controlla di essere nel gruppo «input».",
                    f.keyboards.load(Ordering::Relaxed)
                ),
            );
        });
    }

    fn page_options(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        card(ui, "Cursore", |ui| {
            ui.checkbox(&mut cfg.filter_enabled, "Filtro anti-tremolio (1€)");
            ui.horizontal(|ui| {
                ui.label("Stabilità da fermo");
                ui.add(
                    egui::Slider::new(&mut cfg.filter_min_cutoff, 0.1..=5.0)
                        .logarithmic(true)
                        .suffix(" Hz"),
                );
            });
            hint(ui, "Più basso = cursore più fermo quando la testa è ferma, ma più lento nei piccoli movimenti.");
            ui.horizontal(|ui| {
                ui.label("Reattività nei movimenti");
                ui.add(egui::Slider::new(&mut cfg.filter_beta, 0.0..=0.1));
            });
            hint(
                ui,
                "Più alto = meno ritardo quando giri la testa velocemente.",
            );
            ui.add_space(6.0);
            ui.checkbox(&mut cfg.pause_on_mouse, "Pausa quando usi il mouse vero");
            ui.horizontal(|ui| {
                ui.label("La testa riprende dopo una rotazione di");
                ui.add(egui::Slider::new(&mut cfg.resume_deg, 1.0..=15.0).suffix("°"));
            });
            ui.checkbox(
                &mut cfg.mouse_on_at_start,
                "Attiva il mouse all'avvio se le calibrazioni sono ripristinate",
            );
        });
        ui.add_space(10.0);
        card(ui, "Montaggio del telefono", |ui| {
            let state = &self.state;
            let current = state.head.lock().unwrap().forward();
            let mut selected = current;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("forward_axis")
                    .selected_text(selected.label())
                    .show_ui(ui, |ui| {
                        for axis in ForwardAxis::ALL {
                            ui.selectable_value(&mut selected, axis, axis.label());
                        }
                    });
                let red = egui::Button::new(RichText::new("Ricentra").color(BAD))
                    .stroke(Stroke::new(1.0, BAD));
                if ui
                    .add(red)
                    .on_hover_text("Cancella le calibrazioni")
                    .clicked()
                {
                    run_action(state, Action::Recenter);
                }
            });
            if selected != current {
                state.head.lock().unwrap().set_forward(selected);
                state.pointer.lock().unwrap().clear_calibrations();
                state.pointer_flags.dirty.store(true, Ordering::Release);
            }
            hint(
                ui,
                "Cambiare montaggio o ricentrare cancella le calibrazioni.",
            );
        });
        ui.add_space(10.0);
        card(ui, "opentrack (giochi)", |ui| {
            let state = &self.state;
            ui.horizontal(|ui| {
                let mut enabled = state.opentrack_enabled.load(Ordering::Relaxed);
                if ui.checkbox(&mut enabled, "Invia a opentrack").changed() {
                    state.opentrack_enabled.store(enabled, Ordering::Relaxed);
                }
                ui.add(egui::TextEdit::singleline(&mut cfg.opentrack_addr).desired_width(180.0));
                if cfg.opentrack_addr.parse::<SocketAddr>().is_err() {
                    ui.colored_label(BAD, "indirizzo non valido");
                }
            });
        });
        ui.add_space(10.0);
        if let Some(p) = persist::config_path() {
            hint(ui, format!("Impostazioni salvate in {}", p.display()));
        }
    }

    fn page_diagnostics(&mut self, ui: &mut egui::Ui, hz: f64) {
        let state = &self.state;
        card(ui, "Telefono", |ui| {
            let addr = *state.phone_addr.lock().unwrap();
            ui.horizontal(|ui| {
                match addr {
                    Some(a) => ui.label(format!("Collegato da {a}")),
                    None => ui.label("In attesa del primo pacchetto"),
                };
                if addr.is_some()
                    && ui
                        .button("Dimentica telefono")
                        .on_hover_text("Cancella anche le calibrazioni")
                        .clicked()
                {
                    state.forget_phone();
                    state.pointer_flags.dirty.store(true, Ordering::Release);
                }
            });
            ui.label(format!("Frequenza: {hz:.0} campioni/s"));
        });
        ui.add_space(10.0);
        card(ui, "Rete", |ui| {
            let s = &state.stats;
            egui::Grid::new("stats")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for (k, v) in [
                        ("Pacchetti validi", s.valid_packets.load(Ordering::Relaxed)),
                        ("Non validi", s.invalid_packets.load(Ordering::Relaxed)),
                        (
                            "Da altri mittenti",
                            s.foreign_packets.load(Ordering::Relaxed),
                        ),
                        ("Campioni", s.samples.load(Ordering::Relaxed)),
                        (
                            "Fuori ordine scartati",
                            s.late_samples.load(Ordering::Relaxed),
                        ),
                    ] {
                        ui.label(RichText::new(k).color(MUTED));
                        ui.label(RichText::new(v.to_string()).monospace());
                        ui.end_row();
                    }
                });
            let sync = state.clock_sync.lock().unwrap().clone();
            match (sync.offset_ns(), sync.best_rtt_ns()) {
                (Some(offset), Some(rtt)) => ui.label(format!(
                    "Offset orologi (telefono−PC): {:.3} ms · RTT minimo {:.2} ms",
                    offset as f64 / 1e6,
                    rtt as f64 / 1e6
                )),
                _ => ui.label("Offset orologi: in attesa di pong"),
            };
            if let Some(sample) = state.buffer.lock().unwrap().latest() {
                ui.label(
                    RichText::new(format!(
                        "Ultimo quaternione ({:+.3}, {:+.3}, {:+.3}, {:+.3})",
                        sample.quat[0], sample.quat[1], sample.quat[2], sample.quat[3]
                    ))
                    .monospace()
                    .color(MUTED),
                );
            }
        });
        ui.add_space(10.0);
        card(ui, "Mouse", |ui| {
            let f = &state.pointer_flags;
            let ps = state.pointer.lock().unwrap();
            ui.label(format!("Stato: {}", ps.status));
            ui.label(format!(
                "Tasti globali da {} tastiere · pausa da {} mouse",
                f.keyboards.load(Ordering::Relaxed),
                f.mice.load(Ordering::Relaxed)
            ));
            for m in &ps.monitors {
                ui.label(
                    RichText::new(format!("{}: {}×{} in ({}, {})", m.name, m.w, m.h, m.x, m.y))
                        .monospace()
                        .color(MUTED),
                );
            }
        });
    }
}
