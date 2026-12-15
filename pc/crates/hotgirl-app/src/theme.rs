//! Color themes of the main window.

use std::sync::atomic::{AtomicUsize, Ordering};

use egui::Color32;

pub struct Theme {
    pub id: &'static str,
    pub name_it: &'static str,
    pub name_en: &'static str,
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub card_edge: Color32,
    /// Fill of buttons and inner boxes.
    pub widget: Color32,
    pub widget_hover: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_dim: Color32,
    /// Text drawn on an `accent` fill.
    pub on_accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const THEMES: [Theme; 6] = [
    Theme {
        id: "notte",
        name_it: "Notte (ciano)",
        name_en: "Night (cyan)",
        dark: true,
        bg: rgb(0x12, 0x14, 0x19),
        panel: rgb(0x17, 0x1a, 0x21),
        card: rgb(0x1e, 0x22, 0x2b),
        card_edge: rgb(0x2a, 0x2f, 0x3a),
        widget: rgb(0x2a, 0x30, 0x3c),
        widget_hover: rgb(0x35, 0x3c, 0x4a),
        text: rgb(0xe6, 0xe8, 0xee),
        muted: rgb(0x8b, 0x92, 0xa3),
        accent: rgb(0x00, 0xc8, 0xe6),
        accent_dim: rgb(0x0b, 0x4a, 0x56),
        on_accent: rgb(0x00, 0x00, 0x00),
        good: rgb(0x3d, 0xd6, 0x8c),
        warn: rgb(0xf5, 0xb7, 0x3b),
        bad: rgb(0xf2, 0x5f, 0x5c),
    },
    Theme {
        id: "viola",
        name_it: "Viola",
        name_en: "Violet",
        dark: true,
        bg: rgb(0x14, 0x11, 0x1c),
        panel: rgb(0x1a, 0x16, 0x24),
        card: rgb(0x22, 0x1c, 0x2f),
        card_edge: rgb(0x33, 0x2a, 0x45),
        widget: rgb(0x30, 0x27, 0x42),
        widget_hover: rgb(0x3d, 0x32, 0x54),
        text: rgb(0xec, 0xe6, 0xf5),
        muted: rgb(0x9a, 0x8f, 0xb0),
        accent: rgb(0xb7, 0x8c, 0xff),
        accent_dim: rgb(0x47, 0x33, 0x70),
        on_accent: rgb(0x14, 0x0a, 0x26),
        good: rgb(0x5e, 0xe0, 0xa0),
        warn: rgb(0xf7, 0xc1, 0x5a),
        bad: rgb(0xff, 0x6b, 0x8b),
    },
    Theme {
        id: "ambra",
        name_it: "Ambra",
        name_en: "Amber",
        dark: true,
        bg: rgb(0x16, 0x13, 0x0f),
        panel: rgb(0x1c, 0x18, 0x13),
        card: rgb(0x25, 0x20, 0x19),
        card_edge: rgb(0x38, 0x30, 0x25),
        widget: rgb(0x34, 0x2c, 0x22),
        widget_hover: rgb(0x42, 0x38, 0x2b),
        text: rgb(0xf3, 0xec, 0xe2),
        muted: rgb(0xa8, 0x9b, 0x88),
        accent: rgb(0xff, 0xa9, 0x3d),
        accent_dim: rgb(0x6b, 0x45, 0x14),
        on_accent: rgb(0x1e, 0x12, 0x00),
        good: rgb(0x8b, 0xd4, 0x6a),
        warn: rgb(0xff, 0xd3, 0x5c),
        bad: rgb(0xff, 0x6a, 0x55),
    },
    Theme {
        id: "foresta",
        name_it: "Foresta",
        name_en: "Forest",
        dark: true,
        bg: rgb(0x0f, 0x16, 0x13),
        panel: rgb(0x13, 0x1c, 0x18),
        card: rgb(0x19, 0x25, 0x20),
        card_edge: rgb(0x25, 0x36, 0x2f),
        widget: rgb(0x23, 0x33, 0x2c),
        widget_hover: rgb(0x2d, 0x41, 0x38),
        text: rgb(0xe4, 0xf0, 0xea),
        muted: rgb(0x8a, 0xa3, 0x97),
        accent: rgb(0x4c, 0xe0, 0x9b),
        accent_dim: rgb(0x16, 0x55, 0x3c),
        on_accent: rgb(0x00, 0x1d, 0x10),
        good: rgb(0x4c, 0xe0, 0x9b),
        warn: rgb(0xf0, 0xc0, 0x4e),
        bad: rgb(0xf2, 0x6d, 0x5c),
    },
    Theme {
        id: "chiaro",
        name_it: "Chiaro",
        name_en: "Light",
        dark: false,
        bg: rgb(0xf1, 0xf3, 0xf7),
        panel: rgb(0xe6, 0xe9, 0xef),
        card: rgb(0xff, 0xff, 0xff),
        card_edge: rgb(0xd5, 0xda, 0xe3),
        widget: rgb(0xe4, 0xe8, 0xef),
        widget_hover: rgb(0xd6, 0xdc, 0xe6),
        text: rgb(0x1b, 0x1f, 0x27),
        muted: rgb(0x60, 0x68, 0x78),
        accent: rgb(0x00, 0x7a, 0xcc),
        accent_dim: rgb(0xcc, 0xe6, 0xf7),
        on_accent: rgb(0xff, 0xff, 0xff),
        good: rgb(0x1e, 0x9e, 0x5a),
        warn: rgb(0xc7, 0x84, 0x00),
        bad: rgb(0xd6, 0x3a, 0x37),
    },
    Theme {
        id: "contrasto",
        name_it: "Alto contrasto",
        name_en: "High contrast",
        dark: true,
        bg: rgb(0x00, 0x00, 0x00),
        panel: rgb(0x00, 0x00, 0x00),
        card: rgb(0x0a, 0x0a, 0x0a),
        card_edge: rgb(0xff, 0xff, 0xff),
        widget: rgb(0x1a, 0x1a, 0x1a),
        widget_hover: rgb(0x33, 0x33, 0x33),
        text: rgb(0xff, 0xff, 0xff),
        muted: rgb(0xd0, 0xd0, 0xd0),
        accent: rgb(0xff, 0xea, 0x00),
        accent_dim: rgb(0x4d, 0x46, 0x00),
        on_accent: rgb(0x00, 0x00, 0x00),
        good: rgb(0x00, 0xff, 0x6a),
        warn: rgb(0xff, 0xb0, 0x00),
        bad: rgb(0xff, 0x40, 0x40),
    },
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn set(id: &str) {
    let i = THEMES.iter().position(|t| t.id == id).unwrap_or(0);
    CURRENT.store(i, Ordering::Relaxed);
}

pub fn index() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

/// The current theme.
pub fn t() -> &'static Theme {
    &THEMES[index()]
}

impl Theme {
    pub fn name(&self) -> &'static str {
        crate::i18n::tr(self.name_it, self.name_en)
    }
}
