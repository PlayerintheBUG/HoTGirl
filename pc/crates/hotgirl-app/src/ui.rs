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
use crate::i18n::{tr, LANGUAGES};
use crate::persist::{self, Config, NodAction};
use crate::pointer::run_action;
use crate::theme::{self, Theme};
use crate::{trf, AppState};
use hotgirl_core::flick::FlickDir;

fn th() -> &'static Theme {
    theme::t()
}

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
            Page::Overview => tr("Panoramica", "Overview"),
            Page::Calibration => tr("Calibrazione", "Calibration"),
            Page::Hotkeys => tr("Tasti rapidi", "Hotkeys"),
            Page::Options => tr("Opzioni", "Options"),
            Page::Diagnostics => tr("Diagnostica", "Diagnostics"),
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
    /// Theme the style was built for.
    styled: Option<usize>,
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
            styled: None,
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
    let t = th();
    let mut v = if t.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = th().bg;
    v.window_fill = th().panel;
    v.extreme_bg_color = if t.dark {
        t.bg.linear_multiply(0.75)
    } else {
        Color32::WHITE
    };
    v.faint_bg_color = th().card;
    v.override_text_color = Some(th().text);
    v.hyperlink_color = th().accent;
    v.selection.bg_fill = th().accent_dim;
    v.selection.stroke = Stroke::new(1.0_f32, th().accent);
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
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, th().card_edge);
    v.widgets.inactive.weak_bg_fill = t.widget;
    v.widgets.inactive.bg_fill = t.widget;
    v.widgets.hovered.weak_bg_fill = t.widget_hover;
    v.widgets.hovered.bg_fill = t.widget_hover;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.fg_stroke.color = t.text;
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, th().accent);
    v.widgets.active.weak_bg_fill = th().accent_dim;
    v.widgets.active.bg_fill = th().accent_dim;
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
        .fill(th().card)
        .stroke(Stroke::new(1.0_f32, th().card_edge))
        .rounding(12.0)
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(17.0).strong().color(th().text));
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// A small colored status pill.
fn chip(ui: &mut egui::Ui, color: Color32, text: &str) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.6)))
        .rounding(20.0)
        .inner_margin(egui::Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, p) = ui.allocate_painter(Vec2::splat(8.0), Sense::hover());
                p.circle_filled(r.rect.center(), 4.0, color);
                ui.label(RichText::new(text).size(13.5).color(th().text));
            });
        });
}

fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32, width: f32) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(16.0)
                .strong()
                .color(th().on_accent),
        )
        .fill(color)
        .rounding(10.0)
        .min_size(Vec2::new(width, 40.0)),
    )
}

fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(13.0).color(th().muted));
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
        if self.styled != Some(theme::index()) {
            setup_style(ctx);
            self.styled = Some(theme::index());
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
                    .fill(th().panel)
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0)),
            )
            .show(ctx, |ui| self.top_bar(ui, hz));

        egui::SidePanel::left("nav")
            .exact_width(190.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(th().panel)
                    .inner_margin(egui::Margin::symmetric(12.0, 16.0)),
            )
            .show(ctx, |ui| {
                for page in Page::ALL {
                    let selected = self.page == page;
                    let text = RichText::new(format!("{}  {}", page.icon(), page.label()))
                        .size(16.0)
                        .color(if selected { th().accent } else { th().text });
                    let b = egui::Button::new(text)
                        .fill(if selected {
                            th().accent_dim.gamma_multiply(0.6)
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
            .frame(egui::Frame::none().fill(th().bg).inner_margin(18.0))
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
            cfg.apply_globals();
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
            ui.label(
                RichText::new("HoTGirl")
                    .size(24.0)
                    .strong()
                    .color(th().text),
            );
            ui.label(RichText::new("head tracker").size(15.0).color(th().muted));
            ui.add_space(16.0);
            let stale = state.is_stale(&state.epoch);
            let phone = state.phone_addr.lock().unwrap().is_some();
            if !phone {
                chip(
                    ui,
                    th().bad,
                    tr("Telefono non collegato", "Phone not connected"),
                );
            } else if stale {
                chip(ui, th().warn, tr("Telefono: nessun dato", "Phone: no data"));
            } else {
                chip(
                    ui,
                    th().good,
                    &trf!("Telefono · {hz:.0} Hz", "Phone · {hz:.0} Hz"),
                );
            }
            let on = state.pointer_flags.enabled.load(Ordering::Acquire);
            chip(
                ui,
                if on { th().accent } else { th().muted },
                if on {
                    tr("Mouse attivo", "Mouse on")
                } else {
                    tr("Mouse spento", "Mouse off")
                },
            );
            let ps = state.pointer.lock().unwrap();
            let (n, total) = (ps.cals.len(), ps.monitors.len());
            chip(
                ui,
                if n == 0 {
                    th().bad
                } else if n < total {
                    th().warn
                } else {
                    th().good
                },
                &trf!(
                    "{n}/{total} monitor calibrati",
                    "{n}/{total} monitors calibrated"
                ),
            );
            chip(
                ui,
                if ps.anchor.is_some() {
                    th().good
                } else {
                    th().muted
                },
                if ps.anchor.is_some() {
                    tr("Adesivo registrato", "Sticker recorded")
                } else {
                    tr("Adesivo mancante", "No sticker")
                },
            );
            drop(ps);
            if let Some(st) = state.phone_status() {
                if let Some((color, text)) = battery_text(&st) {
                    chip(ui, color, &text);
                }
            }
        });
    }

    /// Big on/off control.
    fn mouse_toggle(&mut self, ui: &mut egui::Ui, cfg: &Config) {
        let flags = &self.state.pointer_flags;
        let on = flags.enabled.load(Ordering::Acquire);
        let clicked = if on {
            primary_button(
                ui,
                tr("●  Mouse con la testa ATTIVO", "●  Head mouse ON"),
                th().accent,
                ui.available_width(),
            )
            .clicked()
        } else {
            ui.add(
                egui::Button::new(
                    RichText::new(tr(
                        "○  Mouse con la testa spento: clicca per attivare",
                        "○  Head mouse off: click to turn on",
                    ))
                    .size(16.0)
                    .color(th().text),
                )
                .fill(th().widget)
                .stroke(Stroke::new(1.0_f32, th().card_edge))
                .rounding(10.0)
                .min_size(Vec2::new(ui.available_width(), 40.0)),
            )
            .clicked()
        };
        if clicked {
            run_action(&self.state, Action::ToggleMouse);
        }
        if let Some(k) = binding_text(cfg, Action::ToggleMouse) {
            hint(
                ui,
                trf!("Da qualunque finestra: {k}", "From any window: {k}"),
            );
        }
    }

    fn page_overview(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        if self.state.phone_addr.lock().unwrap().is_none() {
            self.pairing_card(ui);
            ui.add_space(10.0);
        }
        card(ui, tr("Mouse", "Mouse"), |ui| {
            self.mouse_toggle(ui, cfg);
            let ps = self.state.pointer.lock().unwrap();
            ui.label(trf!("Stato: {}", "Status: {}", ps.status));
            if !ps.last_message.is_empty() {
                ui.label(RichText::new(&ps.last_message).color(th().accent));
            }
        });
        ui.add_space(10.0);
        card(ui, tr("Desktop", "Desktop"), |ui| {
            let sel = self.calibration.monitor;
            if let Some(i) = self.desktop_map(ui, Some(sel), false) {
                self.calibration.monitor = i;
            }
        });
        ui.add_space(10.0);
        ui.columns(2, |cols| {
            card(&mut cols[0], tr("Testa", "Head"), |ui| self.pose_view(ui));
            card(&mut cols[1], tr("Azioni rapide", "Quick actions"), |ui| {
                let delayed = self.delayed.map(|d| d.1);
                for (action, text) in [
                    (Action::Reanchor, Action::Reanchor.label()),
                    (Action::SetSticker, Action::SetSticker.label()),
                ] {
                    let label = if delayed == Some(action) {
                        tr("Ora punta l'adesivo…", "Now point at the sticker…").to_string()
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
                    trf!(
                        "Dopo il clic hai {:.1} s per puntare l'adesivo. Coi tasti rapidi: {} e {}.",
                        "After the click you have {:.1} s to point at the sticker. With hotkeys: {} and {}.",
                        BUTTON_DELAY.as_secs_f32(),
                        binding_text(cfg, Action::Reanchor).unwrap_or("—".into()),
                        binding_text(cfg, Action::SetSticker).unwrap_or("—".into())
                    ),
                );
                ui.add_space(4.0);
                ui.checkbox(
                    &mut cfg.filter_enabled,
                    tr("Filtro anti-tremolio", "Anti-jitter filter"),
                );
                ui.checkbox(
                    &mut cfg.pause_on_mouse,
                    tr("Pausa quando usi il mouse vero", "Pause while you use the real mouse"),
                );
            });
        });
    }

    /// Draws the monitors to scale. Returns the index of a clicked monitor.
    fn desktop_map(&self, ui: &mut egui::Ui, selected: Option<usize>, pick: bool) -> Option<usize> {
        let ps = self.state.pointer.lock().unwrap();
        let monitors = ps.monitors.clone();
        if monitors.is_empty() {
            ui.colored_label(
                th().warn,
                tr(
                    "Monitor non rilevati: serve kscreen-doctor (KDE Plasma).",
                    "Monitors not found: kscreen-doctor is needed (KDE Plasma).",
                ),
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
                th().accent_dim.gamma_multiply(0.7)
            } else {
                th().card_edge
            };
            painter.rect_filled(r, 10.0, fill);
            let stroke = if is_sel {
                Stroke::new(3.0_f32, th().accent)
            } else if resp.hovered() && pick && r.contains(resp.hover_pos().unwrap_or_default()) {
                Stroke::new(2.0_f32, th().muted)
            } else {
                Stroke::new(1.0_f32, th().muted.gamma_multiply(0.5))
            };
            painter.rect_stroke(r, 10.0, stroke);
            // Bezel sticker mark.
            painter.circle_filled(
                Pos2::new(r.center().x, r.min.y + 1.0),
                3.5,
                if ps.anchor.is_some() {
                    th().good
                } else {
                    th().muted
                },
            );
            painter.text(
                r.center() - Vec2::new(0.0, 12.0),
                Align2::CENTER_CENTER,
                &m.name,
                FontId::proportional(16.0),
                th().text,
            );
            let sub = match cal {
                Some(c) => trf!("calibrato · {:.1}°", "calibrated · {:.1}°", c.rms_deg),
                None => tr("da calibrare", "not calibrated").into(),
            };
            painter.text(
                r.center() + Vec2::new(0.0, 12.0),
                Align2::CENTER_CENTER,
                sub,
                FontId::proportional(13.0),
                if cal.is_some() {
                    th().accent
                } else {
                    th().muted
                },
            );
            if resp.clicked() && r.contains(resp.interact_pointer_pos().unwrap_or_default()) {
                clicked = Some(i);
            }
        }
        if let Some(p) = ps.last_point {
            if self.state.pointer_flags.enabled.load(Ordering::Acquire) {
                painter.circle_stroke(to(p[0], p[1]), 6.0, Stroke::new(2.5_f32, th().accent));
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
            p.circle_filled(c, rad, th().widget.gamma_multiply(0.6));
            p.circle_stroke(c, rad, Stroke::new(1.0_f32, th().card_edge));
            p.circle_stroke(c, rad / 2.0, Stroke::new(1.0_f32, th().card_edge));
            p.line_segment(
                [c - Vec2::new(rad, 0.0), c + Vec2::new(rad, 0.0)],
                Stroke::new(1.0_f32, th().card_edge),
            );
            p.line_segment(
                [c - Vec2::new(0.0, rad), c + Vec2::new(0.0, rad)],
                Stroke::new(1.0_f32, th().card_edge),
            );
            // ±45° to the edge; yaw left = left, pitch up = up.
            let k = rad / 45.0;
            let dot = c + Vec2::new(
                (-pose.yaw_deg as f32 * k).clamp(-rad, rad),
                (-pose.pitch_deg as f32 * k).clamp(-rad, rad),
            );
            let roll = (pose.roll_deg as f32).to_radians();
            let d = Vec2::new(roll.cos(), -roll.sin()) * 14.0;
            p.line_segment([dot - d, dot + d], Stroke::new(2.0_f32, th().accent));
            p.circle_filled(dot, 5.0, th().accent);
            ui.vertical(|ui| {
                for (name, v) in [
                    ("Yaw", pose.yaw_deg),
                    ("Pitch", pose.pitch_deg),
                    ("Roll", pose.roll_deg),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).color(th().muted));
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
        card(
            ui,
            tr("1 · Scegli il monitor", "1 · Pick the monitor"),
            |ui| {
                hint(
                ui,
                tr(
                    "Clicca il monitor da calibrare, poi sposta questa finestra su quel monitor.",
                    "Click the monitor to calibrate, then move this window to that monitor.",
                ),
            );
                if let Some(i) = self.desktop_map(ui, Some(self.calibration.monitor), true) {
                    self.calibration.monitor = i;
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Diagonale", "Diagonal"));
                    ui.add(
                        egui::DragValue::new(&mut cfg.diagonal_in)
                            .range(10.0..=60.0)
                            .speed(0.5)
                            .suffix(tr(" pollici", " inches")),
                    );
                    ui.add_space(12.0);
                    ui.checkbox(
                        &mut cfg.dense_grid,
                        tr(
                            "Griglia 4×4 (17 punti, più precisa)",
                            "4×4 grid (17 points, more accurate)",
                        ),
                    );
                });
            },
        );
        ui.add_space(10.0);
        card(ui, tr("2 · Calibra", "2 · Calibrate"), |ui| {
            let ps = self.state.pointer.lock().unwrap();
            let name = ps
                .monitors
                .get(self.calibration.monitor)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            let others = ps.cals.iter().any(|c| c.monitor.name != name);
            drop(ps);
            if others {
                hint(ui, tr("Altri monitor sono già calibrati: questo userà lo stesso riferimento (niente ricentra).", "Other monitors are already calibrated: this one uses the same reference (no recentering)."));
            } else {
                hint(
                    ui,
                    tr(
                        "È il primo monitor: il punto centrale fa anche da ricentra.",
                        "This is the first monitor: the center point also recenters.",
                    ),
                );
            }
            if primary_button(
                ui,
                &trf!(
                    "Avvia la calibrazione di {name}",
                    "Start calibrating {name}"
                ),
                th().accent,
                ui.available_width(),
            )
            .clicked()
            {
                self.calibration.start(ctx, &self.state);
            }
            hint(ui, tr("Punta il naso su ogni bersaglio e premi Spazio. Alla fine: S registra l'adesivo, T test, D deriva, Esc esce.", "Point your nose at each target and press Space. At the end: S records the sticker, T test, D drift, Esc exits."));
        });
        ui.add_space(10.0);
        card(ui, tr("Monitor calibrati", "Calibrated monitors"), |ui| {
            let mut ps = self.state.pointer.lock().unwrap();
            if ps.cals.is_empty() {
                hint(ui, tr("Nessuno.", "None."));
            }
            let mut remove = None;
            for (i, c) in ps.cals.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&c.monitor.name).strong());
                    ui.label(trf!("modello {}", "model {}", c.calibration.model.label()));
                    ui.label(
                        RichText::new(trf!("errore RMS {:.1}°", "RMS error {:.1}°", c.rms_deg))
                            .color(th().accent),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(tr("Elimina", "Delete")).clicked() {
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
                if ui
                    .button(tr(
                        "Cancella tutte le calibrazioni",
                        "Clear all calibrations",
                    ))
                    .clicked()
                {
                    ps.clear_calibrations();
                    self.state
                        .pointer_flags
                        .dirty
                        .store(true, Ordering::Release);
                }
            }
            if let Some(path) = &self.calibration.log_path {
                hint(
                    ui,
                    trf!(
                        "Registro dell'ultima calibrazione: {path}",
                        "Log of the last calibration: {path}"
                    ),
                );
            }
        });
    }

    fn page_hotkeys(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        let capturing = *self.state.hotkey_capture.lock().unwrap();
        card(ui, tr("Tasti rapidi globali", "Global hotkeys"), |ui| {
            hint(ui, tr("Funzionano da qualunque finestra. Clicca + e premi la nuova combinazione (Esc annulla).", "They work from any window. Click + and press the new combination (Esc cancels)."));
            ui.add_space(6.0);
            let mut cancel_capture = false;
            for entry in cfg.hotkeys.iter_mut() {
                egui::Frame::none()
                    .fill(th().widget.gamma_multiply(0.5))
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
                                    if ui.button(tr("Annulla", "Cancel")).clicked() {
                                        cancel_capture = true;
                                    }
                                    ui.label(
                                        RichText::new(tr(
                                            "Premi la combinazione…",
                                            "Press the combination…",
                                        ))
                                        .color(th().accent),
                                    );
                                } else if ui
                                    .button("+")
                                    .on_hover_text(tr(
                                        "Aggiungi una combinazione",
                                        "Add a combination",
                                    ))
                                    .clicked()
                                {
                                    *self.state.hotkey_capture.lock().unwrap() = Some(entry.action);
                                }
                                let mut remove = None;
                                for (i, b) in entry.bindings.iter().enumerate().rev() {
                                    let t =
                                        RichText::new(format!("{}  ×", b.display())).monospace();
                                    if ui
                                        .add(egui::Button::new(t).fill(th().accent_dim))
                                        .on_hover_text(tr(
                                            "Clicca per rimuovere",
                                            "Click to remove",
                                        ))
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                }
                                if let Some(i) = remove {
                                    entry.bindings.remove(i);
                                }
                                if entry.bindings.is_empty() && capturing != Some(entry.action) {
                                    ui.label(
                                        RichText::new(tr("nessun tasto", "no key"))
                                            .color(th().muted),
                                    );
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
            if ui
                .button(tr(
                    "Ripristina i tasti predefiniti",
                    "Restore default hotkeys",
                ))
                .clicked()
            {
                cfg.hotkeys = hotkeys::defaults();
            }
            let f = &self.state.pointer_flags;
            hint(
                ui,
                trf!(
                    "Letti da {} tastiere. Se un tasto non risponde, controlla di essere nel gruppo «input».",
                    "Read from {} keyboards. If a key does nothing, check that you are in the \"input\" group.",
                    f.keyboards.load(Ordering::Relaxed)
                ),
            );
        });
    }

    fn page_options(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        card(ui, tr("Aspetto e lingua", "Look and language"), |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Tema", "Theme"));
                egui::ComboBox::from_id_salt("theme")
                    .selected_text(theme::THEMES[theme::index()].name())
                    .show_ui(ui, |ui| {
                        for t in &theme::THEMES {
                            if ui.selectable_label(cfg.theme == t.id, t.name()).clicked() {
                                cfg.theme = t.id.into();
                            }
                        }
                    });
                ui.add_space(16.0);
                ui.label(tr("Lingua", "Language"));
                for (code, name) in LANGUAGES {
                    if ui.selectable_label(cfg.language == code, name).clicked() {
                        cfg.language = code.into();
                    }
                }
            });
            // Theme swatches: click to pick.
            ui.horizontal_wrapped(|ui| {
                for t in &theme::THEMES {
                    let (r, p) = ui.allocate_painter(Vec2::new(92.0, 46.0), Sense::click());
                    let rect = r.rect;
                    p.rect_filled(rect, 8.0, t.bg);
                    p.rect_filled(
                        Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::new(46.0, 14.0)),
                        4.0,
                        t.card,
                    );
                    p.circle_filled(rect.min + Vec2::new(72.0, 15.0), 7.0, t.accent);
                    p.text(
                        rect.min + Vec2::new(8.0, 32.0),
                        Align2::LEFT_CENTER,
                        t.name(),
                        FontId::proportional(11.5),
                        t.text,
                    );
                    let sel = cfg.theme == t.id;
                    p.rect_stroke(
                        rect,
                        8.0,
                        if sel {
                            Stroke::new(2.5_f32, th().accent)
                        } else {
                            Stroke::new(1.0_f32, th().card_edge)
                        },
                    );
                    if r.clicked() {
                        cfg.theme = t.id.into();
                    }
                }
            });
        });
        ui.add_space(10.0);
        self.filter_card(ui, cfg);
        ui.add_space(10.0);
        self.rate_card(ui, cfg);
        ui.add_space(10.0);
        card(
            ui,
            tr("Mouse vero e avvio", "Real mouse and startup"),
            |ui| {
                ui.checkbox(
                    &mut cfg.pause_on_mouse,
                    tr(
                        "Pausa quando usi il mouse vero",
                        "Pause while you use the real mouse",
                    ),
                );
                ui.horizontal(|ui| {
                    ui.label(tr(
                        "La testa riprende dopo una rotazione di",
                        "The head takes over again after turning by",
                    ));
                    ui.add(egui::Slider::new(&mut cfg.resume_deg, 1.0..=15.0).suffix("°"));
                });
                ui.checkbox(
                    &mut cfg.mouse_on_at_start,
                    tr(
                        "Attiva il mouse all'avvio se le calibrazioni sono ripristinate",
                        "Turn the mouse on at startup when calibrations are restored",
                    ),
                );
            },
        );
        ui.add_space(10.0);
        card(
            ui,
            tr(
                "Correzione automatica e clic",
                "Automatic correction and clicks",
            ),
            |ui| {
                ui.checkbox(
                    &mut cfg.learn_from_mouse,
                    tr(
                        "Impara dalle correzioni col mouse vero",
                        "Learn from corrections with the real mouse",
                    ),
                );
                hint(
                    ui,
                    tr(
                        "Quando ritocchi il cursore col mouse e poi clicchi, la distanza da dove puntava la testa è l'errore: ogni clic ne corregge una parte. Serve \"Pausa quando usi il mouse vero\" e KDE Plasma 6.",
                        "When you nudge the cursor with the mouse and then click, the distance from where your head pointed is the error: each click fixes part of it. Needs \"Pause while you use the real mouse\" and KDE Plasma 6.",
                    ),
                );
                ui.add_enabled_ui(cfg.learn_from_mouse, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr("Correzione per clic", "Correction per click"));
                        ui.add(egui::Slider::new(&mut cfg.learn_rate_pct, 5.0..=60.0).suffix(" %"));
                    });
                    let (n, last) = self.state.pointer.lock().unwrap().learned;
                    if n > 0 {
                        ui.label(trf!(
                            "Correzioni imparate: {n} · ultima {last:.2}°",
                            "Corrections learned: {n} · last {last:.2}°"
                        ));
                    }
                });
                ui.add_space(6.0);
                ui.checkbox(
                    &mut cfg.nod_click,
                    tr("Clic con un cenno della testa", "Click with a head flick"),
                );
                hint(
                    ui,
                    tr(
                        "Muovi la testa di qualche grado in una direzione e torna in fretta: il cursore torna dove eri partito e parte il clic. Ogni cenno viene scritto nel terminale e nella barra dei messaggi.",
                        "Move your head a few degrees in one direction and back quickly: the cursor returns where you started and clicks. Each flick is logged in the terminal and the message bar.",
                    ),
                );
                ui.add_enabled_ui(cfg.nod_click, |ui| {
                    let nod = &mut cfg.nod;
                    egui::Grid::new("nod_actions").num_columns(2).show(ui, |ui| {
                        for (dir, name) in [
                            (FlickDir::Down, tr("Cenno in giù", "Flick down")),
                            (FlickDir::Up, tr("Cenno in su", "Flick up")),
                            (FlickDir::Left, tr("Cenno a sinistra", "Flick left")),
                            (FlickDir::Right, tr("Cenno a destra", "Flick right")),
                        ] {
                            ui.label(name);
                            let a = &mut nod.actions[dir.index()];
                            egui::ComboBox::from_id_salt(("nod_action", dir.index()))
                                .selected_text(a.label())
                                .show_ui(ui, |ui| {
                                    for opt in NodAction::ALL {
                                        ui.selectable_value(a, opt, opt.label());
                                    }
                                });
                            ui.end_row();
                        }
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("nod_limits").num_columns(2).show(ui, |ui| {
                        ui.label(tr("Velocità minima", "Minimum speed"));
                        ui.add(egui::Slider::new(&mut nod.start_speed_dps, 10.0..=120.0).suffix(" °/s"));
                        ui.end_row();
                        ui.label(tr("Ampiezza minima", "Minimum size"));
                        ui.add(egui::Slider::new(&mut nod.min_depth_deg, 0.5..=8.0).suffix("°"));
                        ui.end_row();
                        ui.label(tr("Ampiezza massima", "Maximum size"));
                        ui.add(egui::Slider::new(&mut nod.max_depth_deg, 3.0..=30.0).suffix("°"));
                        ui.end_row();
                        ui.label(tr("Tempo massimo", "Maximum time"));
                        ui.add(egui::Slider::new(&mut nod.max_duration_s, 0.2..=2.0).suffix(" s"));
                        ui.end_row();
                        ui.label(tr("Ritorno entro", "Back within"));
                        ui.add(egui::Slider::new(&mut nod.return_pct, 10.0..=80.0).suffix(tr(" % dell'ampiezza", " % of the size")));
                        ui.end_row();
                        ui.label(tr("Tolleranza di traverso", "Sideways tolerance"));
                        ui.add(egui::Slider::new(&mut nod.side_deg, 1.0..=10.0).suffix("°"));
                        ui.end_row();
                    });
                    if ui.button(tr("Valori predefiniti", "Defaults")).clicked() {
                        let actions = nod.actions;
                        *nod = persist::NodSettings::default();
                        nod.actions = actions;
                    }
                    if let Some(k) = binding_text(cfg, Action::ToggleNod) {
                        hint(ui, &trf!("Tasto rapido per accenderlo e spegnerlo: {k}", "Hotkey to turn it on and off: {k}"));
                    } else {
                        hint(ui, tr("Puoi assegnare un tasto rapido per accenderlo e spegnerlo nella pagina dei tasti rapidi.", "You can bind a hotkey to turn it on and off on the hotkeys page."));
                    }
                });
                hint(
                    ui,
                    tr(
                        "Per cliccare con la tastiera, assegna un tasto a \"Clic sinistro\" nella pagina dei tasti rapidi.",
                        "To click with the keyboard, bind a key to \"Left click\" on the hotkeys page.",
                    ),
                );
            },
        );
        ui.add_space(10.0);
        card(ui, tr("Montaggio del telefono", "Phone mounting"), |ui| {
            let state = &self.state;
            let current = state.head.lock().unwrap().forward();
            let mut selected = current;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("forward_axis")
                    .selected_text(axis_label(selected))
                    .show_ui(ui, |ui| {
                        for axis in ForwardAxis::ALL {
                            ui.selectable_value(&mut selected, axis, axis_label(axis));
                        }
                    });
                let red =
                    egui::Button::new(RichText::new(tr("Ricentra", "Recenter")).color(th().bad))
                        .stroke(Stroke::new(1.0_f32, th().bad));
                if ui
                    .add(red)
                    .on_hover_text(tr("Cancella le calibrazioni", "Clears the calibrations"))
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
                tr(
                    "Cambiare montaggio o ricentrare cancella le calibrazioni.",
                    "Changing the mounting or recentering clears the calibrations.",
                ),
            );
        });
        ui.add_space(10.0);
        card(ui, tr("opentrack (giochi)", "opentrack (games)"), |ui| {
            let state = &self.state;
            ui.horizontal(|ui| {
                let mut enabled = state.opentrack_enabled.load(Ordering::Relaxed);
                if ui
                    .checkbox(&mut enabled, tr("Invia a opentrack", "Send to opentrack"))
                    .changed()
                {
                    state.opentrack_enabled.store(enabled, Ordering::Relaxed);
                }
                ui.add(egui::TextEdit::singleline(&mut cfg.opentrack_addr).desired_width(180.0));
                if cfg.opentrack_addr.parse::<SocketAddr>().is_err() {
                    ui.colored_label(th().bad, tr("indirizzo non valido", "invalid address"));
                }
            });
        });
        ui.add_space(10.0);
        if let Some(p) = persist::config_path() {
            hint(
                ui,
                trf!(
                    "Impostazioni salvate in {}",
                    "Settings saved in {}",
                    p.display()
                ),
            );
        }
    }

    /// Anti-jitter: presets, one slider, and what it does to the cursor now.
    fn filter_card(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        card(ui, tr("Filtro anti-tremolio", "Anti-jitter filter"), |ui| {
            hint(
                ui,
                tr(
                    "La testa non sta mai perfettamente ferma: il filtro calma i piccoli tremolii quando punti qualcosa, e si fa da parte quando giri la testa in fretta. Più stabile = cursore più fermo ma un po' più «lento» a partire.",
                    "Your head is never perfectly still: the filter calms small tremors while you point at something, and steps aside when you turn your head quickly. Steadier = a stiller cursor that is a bit slower to start moving.",
                ),
            );
            ui.add_space(4.0);
            ui.checkbox(&mut cfg.filter_enabled, tr("Filtro attivo", "Filter on"));
            ui.add_enabled_ui(cfg.filter_enabled, |ui| {
                if !cfg.filter_advanced {
                    ui.horizontal(|ui| {
                        for (it, en, v) in persist::FILTER_PRESETS {
                            let sel = (cfg.filter_strength - v).abs() < 0.5;
                            let b = egui::Button::new(
                                RichText::new(tr(it, en)).color(if sel {
                                    th().on_accent
                                } else {
                                    th().text
                                }),
                            )
                            .fill(if sel { th().accent } else { th().widget })
                            .min_size(Vec2::new(120.0, 32.0));
                            if ui.add(b).clicked() {
                                cfg.filter_strength = v;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("Reattivo", "Responsive"));
                        ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(120.0);
                        ui.add(
                            egui::Slider::new(&mut cfg.filter_strength, 0.0..=100.0)
                                .show_value(false),
                        );
                        ui.label(tr("Stabile", "Steady"));
                    });
                }
                // Live effect, measured on the cursor.
                let jitter = self.state.pointer.lock().unwrap().jitter;
                let on = self.state.pointer_flags.enabled.load(Ordering::Acquire);
                match (on, jitter) {
                    (true, Some((raw, filtered))) => {
                        ui.horizontal(|ui| {
                            ui.label(tr("Tremolio adesso:", "Jitter now:"));
                            ui.label(
                                RichText::new(trf!("{raw:.1} px senza filtro", "{raw:.1} px unfiltered"))
                                    .color(th().muted),
                            );
                            ui.label("→");
                            ui.label(
                                RichText::new(trf!("{filtered:.1} px col filtro", "{filtered:.1} px filtered"))
                                    .strong()
                                    .color(th().accent),
                            );
                        });
                        hint(
                            ui,
                            tr(
                                "Tieni la testa ferma su un punto per leggerlo: sotto 2-3 px il cursore sembra fermo.",
                                "Hold your head still on a spot to read it: below 2-3 px the cursor looks still.",
                            ),
                        );
                    }
                    _ => hint(
                        ui,
                        tr(
                            "Attiva il mouse con la testa per vedere qui quanto tremolio toglie il filtro.",
                            "Turn the head mouse on to see here how much jitter the filter removes.",
                        ),
                    ),
                }
                egui::CollapsingHeader::new(tr("Avanzate", "Advanced"))
                    .id_salt("filter_adv")
                    .show(ui, |ui| {
                        if ui
                            .checkbox(
                                &mut cfg.filter_advanced,
                                tr(
                                    "Imposta a mano i parametri del filtro 1€",
                                    "Set the 1€ filter parameters by hand",
                                ),
                            )
                            .changed()
                            && cfg.filter_advanced
                        {
                            let (c, b) = persist::strength_params(cfg.filter_strength);
                            cfg.filter_min_cutoff = c;
                            cfg.filter_beta = b;
                        }
                        ui.add_enabled_ui(cfg.filter_advanced, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(tr("Taglio minimo", "Min cutoff"));
                                ui.add(
                                    egui::Slider::new(&mut cfg.filter_min_cutoff, 0.05..=5.0)
                                        .logarithmic(true)
                                        .suffix(" Hz"),
                                );
                            });
                            hint(ui, tr(
                                "Più basso = più fermo quando la testa è ferma.",
                                "Lower = stiller when the head is still.",
                            ));
                            ui.horizontal(|ui| {
                                ui.label("Beta");
                                ui.add(
                                    egui::Slider::new(&mut cfg.filter_beta, 0.0..=0.1)
                                        .logarithmic(true)
                                        .smallest_positive(0.0005),
                                );
                            });
                            hint(ui, tr(
                                "Più alto = meno ritardo nei movimenti veloci.",
                                "Higher = less lag on fast movements.",
                            ));
                        });
                        if !cfg.filter_advanced {
                            let (c, b) = persist::strength_params(cfg.filter_strength);
                            hint(
                                ui,
                                trf!(
                                    "Valori attuali: taglio minimo {c:.2} Hz, beta {b:.4}",
                                    "Current values: min cutoff {c:.2} Hz, beta {b:.4}",
                                ),
                            );
                        }
                    });
            });
        });
    }

    /// Phone sampling rate: presets with their battery cost.
    fn rate_card(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        card(
            ui,
            tr("Frequenza del sensore (telefono)", "Sensor rate (phone)"),
            |ui| {
                hint(
                    ui,
                    tr(
                        "Quante volte al secondo il telefono invia la posizione della testa. Più alta = cursore più fluido e meno ritardo, ma più batteria e calore sul telefono (sensore, Wi-Fi e processore lavorano di più).",
                        "How many times per second the phone sends the head position. Higher = smoother cursor and less lag, but more battery and heat on the phone (sensor, Wi-Fi and processor work harder).",
                    ),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (it, en, hz, _, _) in persist::RATE_PRESETS {
                        let sel = cfg.sample_rate_hz == hz;
                        let label = if hz == 0 {
                            tr(it, en).to_string()
                        } else {
                            format!("{} · {hz} Hz", tr(it, en))
                        };
                        let b = egui::Button::new(RichText::new(label).color(if sel {
                            th().on_accent
                        } else {
                            th().text
                        }))
                        .fill(if sel { th().accent } else { th().widget })
                        .min_size(Vec2::new(130.0, 32.0));
                        if ui.add(b).clicked() {
                            cfg.sample_rate_hz = hz;
                        }
                    }
                });
                if let Some(p) = persist::RATE_PRESETS
                    .iter()
                    .find(|p| p.2 == cfg.sample_rate_hz)
                {
                    hint(ui, tr(p.3, p.4));
                }
                let mut custom = cfg.sample_rate_hz.max(1) as f64;
                let max = cfg.sample_rate_hz == 0;
                ui.horizontal(|ui| {
                    ui.label(tr("Su misura", "Custom"));
                    let resp = ui.add_enabled(
                        !max,
                        egui::Slider::new(&mut custom, 25.0..=200.0)
                            .step_by(5.0)
                            .suffix(" Hz"),
                    );
                    if resp.changed() {
                        cfg.sample_rate_hz = custom as u32;
                    }
                });
                // Battery: relative to the most frugal preset, rough.
                let hz = if max { 240 } else { cfg.sample_rate_hz };
                let level = (hz as f32 / 240.0).clamp(0.0, 1.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Consumo batteria", "Battery use"));
                    let (r, p) = ui.allocate_painter(Vec2::new(200.0, 14.0), Sense::hover());
                    p.rect_filled(r.rect, 7.0, th().widget);
                    let color = if level < 0.35 {
                        th().good
                    } else if level < 0.7 {
                        th().warn
                    } else {
                        th().bad
                    };
                    let mut fill = r.rect;
                    fill.set_width(r.rect.width() * level.max(0.08));
                    p.rect_filled(fill, 7.0, color);
                    ui.label(
                        RichText::new(if level < 0.35 {
                            tr("basso", "low")
                        } else if level < 0.7 {
                            tr("medio", "medium")
                        } else {
                            tr("alto", "high")
                        })
                        .color(color),
                    );
                });
                let measured = self.rate.2;
                hint(
                    ui,
                    trf!(
                        "Ricevuti ora: {measured:.0} campioni/s. Il telefono applica la scelta entro un secondo; si può cambiare anche dall'app del telefono.",
                        "Received now: {measured:.0} samples/s. The phone applies the choice within a second; it can also be changed from the phone app.",
                    ),
                );
            },
        );
    }

    /// How to connect a phone: QR code, address and name.
    fn pairing_card(&mut self, ui: &mut egui::Ui) {
        card(ui, tr("Collega il telefono", "Connect the phone"), |ui| {
            let port = self.state.listen_port;
            let ip = local_ip();
            ui.horizontal(|ui| {
                match &ip {
                    Some(ip) => {
                        let url = format!(
                            "hotgirl://{ip}:{port}?name={}",
                            url_encode(&self.state.pc_name)
                        );
                        qr_code(ui, &url, 150.0);
                    }
                    None => {
                        ui.label(tr("Rete non trovata", "No network found"));
                    }
                }
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&self.state.pc_name)
                            .size(18.0)
                            .strong(),
                    );
                    if let Some(ip) = &ip {
                        ui.label(RichText::new(format!("{ip}:{port}")).monospace().size(16.0));
                    }
                    ui.add_space(6.0);
                    hint(
                        ui,
                        tr(
                            "Nell'app HoTGirl del telefono premi «Cerca PC»: questo PC compare da solo se siete sulla stessa rete. Oppure premi «Scansiona QR» e inquadra questo codice.",
                            "In the HoTGirl phone app press \"Find PC\": this PC shows up by itself on the same network. Or press \"Scan QR\" and frame this code.",
                        ),
                    );
                });
            });
        });
    }

    fn page_diagnostics(&mut self, ui: &mut egui::Ui, hz: f64) {
        self.pairing_card(ui);
        ui.add_space(10.0);
        let state = &self.state;
        if let Some(st) = state.phone_status() {
            card(
                ui,
                tr(
                    "Batteria e sensore del telefono",
                    "Phone battery and sensor",
                ),
                |ui| {
                    if let Some((color, text)) = battery_text(&st) {
                        ui.label(RichText::new(text).color(color));
                    }
                    if st.current_ma != i32::MIN {
                        let ma = st.current_ma;
                        ui.label(trf!(
                            "Corrente della batteria: {ma} mA (negativa = si scarica)",
                            "Battery current: {ma} mA (negative = discharging)",
                        ));
                    }
                    ui.label(trf!(
                        "Sensore: {} · {} campioni/s inviati",
                        "Sensor: {} · {} samples/s sent",
                        sensor_name(st.sensor),
                        st.measured_hz
                    ));
                },
            );
            ui.add_space(10.0);
        }
        card(ui, tr("Telefono", "Phone"), |ui| {
            let addr = *state.phone_addr.lock().unwrap();
            ui.horizontal(|ui| {
                match addr {
                    Some(a) => ui.label(trf!("Collegato da {a}", "Connected from {a}")),
                    None => ui.label(tr(
                        "In attesa del primo pacchetto",
                        "Waiting for the first packet",
                    )),
                };
                if addr.is_some()
                    && ui
                        .button(tr("Dimentica telefono", "Forget phone"))
                        .on_hover_text(tr(
                            "Cancella anche le calibrazioni",
                            "Also clears the calibrations",
                        ))
                        .clicked()
                {
                    state.forget_phone();
                    state.pointer_flags.dirty.store(true, Ordering::Release);
                }
            });
            ui.label(trf!(
                "Frequenza: {hz:.0} campioni/s",
                "Rate: {hz:.0} samples/s"
            ));
        });
        ui.add_space(10.0);
        card(ui, tr("Rete", "Network"), |ui| {
            let s = &state.stats;
            egui::Grid::new("stats")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for (k, v) in [
                        (
                            tr("Pacchetti validi", "Valid packets"),
                            s.valid_packets.load(Ordering::Relaxed),
                        ),
                        (
                            tr("Non validi", "Invalid"),
                            s.invalid_packets.load(Ordering::Relaxed),
                        ),
                        (
                            tr("Da altri mittenti", "From other senders"),
                            s.foreign_packets.load(Ordering::Relaxed),
                        ),
                        (tr("Campioni", "Samples"), s.samples.load(Ordering::Relaxed)),
                        (
                            tr("Fuori ordine scartati", "Out of order, dropped"),
                            s.late_samples.load(Ordering::Relaxed),
                        ),
                    ] {
                        ui.label(RichText::new(k).color(th().muted));
                        ui.label(RichText::new(v.to_string()).monospace());
                        ui.end_row();
                    }
                });
            let sync = state.clock_sync.lock().unwrap().clone();
            match (sync.offset_ns(), sync.best_rtt_ns()) {
                (Some(offset), Some(rtt)) => {
                    let (o, r) = (offset as f64 / 1e6, rtt as f64 / 1e6);
                    ui.label(trf!(
                        "Offset orologi (telefono−PC): {o:.3} ms · RTT minimo {r:.2} ms",
                        "Clock offset (phone−PC): {o:.3} ms · min RTT {r:.2} ms",
                    ))
                }
                _ => ui.label(tr(
                    "Offset orologi: in attesa di pong",
                    "Clock offset: waiting for a pong",
                )),
            };
            if let Some(sample) = state.buffer.lock().unwrap().latest() {
                let q = sample.quat;
                ui.label(
                    RichText::new(trf!(
                        "Ultimo quaternione ({:+.3}, {:+.3}, {:+.3}, {:+.3})",
                        "Last quaternion ({:+.3}, {:+.3}, {:+.3}, {:+.3})",
                        q[0],
                        q[1],
                        q[2],
                        q[3]
                    ))
                    .monospace()
                    .color(th().muted),
                );
            }
        });
        ui.add_space(10.0);
        card(ui, tr("Mouse", "Mouse"), |ui| {
            let f = &state.pointer_flags;
            let ps = state.pointer.lock().unwrap();
            ui.label(trf!("Stato: {}", "Status: {}", ps.status));
            let (k, m) = (
                f.keyboards.load(Ordering::Relaxed),
                f.mice.load(Ordering::Relaxed),
            );
            ui.label(trf!(
                "Tasti globali da {k} tastiere · pausa da {m} mouse",
                "Global hotkeys from {k} keyboards · pause from {m} mice",
            ));
            for m in &ps.monitors {
                ui.label(
                    RichText::new(format!("{}: {}×{} in ({}, {})", m.name, m.w, m.h, m.x, m.y))
                        .monospace()
                        .color(th().muted),
                );
            }
        });
    }
}

fn axis_label(a: ForwardAxis) -> &'static str {
    match a {
        ForwardAxis::ScreenOut => tr("Schermo in avanti", "Screen facing forward"),
        ForwardAxis::ScreenIn => tr("Retro in avanti", "Back facing forward"),
        ForwardAxis::Top => tr("Lato alto in avanti", "Top edge forward"),
        ForwardAxis::Bottom => tr("Lato basso in avanti", "Bottom edge forward"),
    }
}

/// Battery chip text and color; a warning color when low or hot.
fn battery_text(st: &hotgirl_protocol::PhoneStatus) -> Option<(Color32, String)> {
    if st.battery_pct > 100 {
        return None;
    }
    let pct = st.battery_pct;
    let mut text = if st.charging {
        trf!("Batteria {pct}% ⚡", "Battery {pct}% ⚡")
    } else {
        trf!("Batteria {pct}%", "Battery {pct}%")
    };
    let mut color = th().good;
    if pct < 15 && !st.charging {
        color = th().bad;
        text.push_str(tr(" · quasi scarica", " · almost empty"));
    } else if pct < 30 && !st.charging {
        color = th().warn;
    }
    if st.temp_decic != i16::MIN {
        let c = st.temp_decic as f32 / 10.0;
        text.push_str(&format!(" · {c:.0} °C"));
        if c >= 45.0 {
            color = th().bad;
            text.push_str(tr(" · troppo caldo", " · too hot"));
        } else if c >= 40.0 && color != th().bad {
            color = th().warn;
            text.push_str(tr(" · caldo", " · warm"));
        }
    }
    Some((color, text))
}

/// Matches the sensor list of the Android app.
fn sensor_name(id: u8) -> &'static str {
    match id {
        0 => tr(
            "Rotazione da giroscopio (Google)",
            "Gyroscope rotation (Google)",
        ),
        1 => tr("Rotazione con bussola", "Rotation with compass"),
        2 => tr(
            "Rotazione da giroscopio AOSP (alta frequenza)",
            "AOSP gyroscope rotation (high rate)",
        ),
        _ => tr("sconosciuto", "unknown"),
    }
}

/// The address other devices on the network reach this PC at. Connecting
/// a UDP socket sends nothing: it only picks the outgoing interface.
fn local_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr()
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_loopback())
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Draws `text` as a QR code, dark on white with a quiet zone.
fn qr_code(ui: &mut egui::Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return;
    };
    let modules: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    let n = (modules.len() as f64).sqrt() as usize;
    let (r, p) = ui.allocate_painter(Vec2::splat(size), Sense::hover());
    p.rect_filled(r.rect, 6.0, Color32::WHITE);
    let cell = size / (n + 8) as f32;
    let origin = r.rect.min + Vec2::splat(cell * 4.0);
    for y in 0..n {
        for x in 0..n {
            if modules[y * n + x] {
                let min = origin + Vec2::new(x as f32 * cell, y as f32 * cell);
                p.rect_filled(
                    Rect::from_min_size(min, Vec2::splat(cell + 0.5)),
                    0.0,
                    Color32::BLACK,
                );
            }
        }
    }
}
