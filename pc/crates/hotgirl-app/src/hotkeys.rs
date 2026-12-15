//! Global hotkeys: actions, key combinations and their defaults.
//!
//! Keys are read from /dev/input by [`crate::pointer`], so a binding is an
//! evdev key name (`KEY_SPACE`, `KEY_F9`, …) plus the modifiers that must be
//! held, exactly: Ctrl+Alt+A does not fire on Ctrl+Alt+Shift+A.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ToggleMouse,
    Reanchor,
    SetSticker,
    ToggleFilter,
    Recenter,
}

impl Action {
    pub const ALL: [Action; 5] = [
        Action::ToggleMouse,
        Action::Reanchor,
        Action::SetSticker,
        Action::ToggleFilter,
        Action::Recenter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::ToggleMouse => "Attiva / disattiva il mouse",
            Action::Reanchor => "Riancora sull'adesivo",
            Action::SetSticker => "Registra l'adesivo",
            Action::ToggleFilter => "Filtro anti-tremolio sì / no",
            Action::Recenter => "Ricentra (cancella le calibrazioni)",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Action::ToggleMouse => "Il cursore segue il naso oppure torna libero.",
            Action::Reanchor => {
                "Punta l'adesivo e resta fermo un secondo: corregge deriva e scivolamenti."
            }
            Action::SetSticker => {
                "Punta l'adesivo e resta fermo un secondo: diventa il riferimento."
            }
            Action::ToggleFilter => "Cursore più stabile o più reattivo.",
            Action::Recenter => "Nuovo riferimento: poi vanno rifatte le calibrazioni.",
        }
    }
}

/// Modifier keys held at a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Binding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    /// evdev key name, e.g. `KEY_SPACE`.
    pub key: String,
}

impl Binding {
    pub fn new(mods: Mods, key: &str) -> Self {
        Self {
            ctrl: mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
            meta: mods.meta,
            key: key.to_string(),
        }
    }

    pub fn mods(&self) -> Mods {
        Mods {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            meta: self.meta,
        }
    }

    pub fn matches(&self, mods: Mods, key: &str) -> bool {
        self.mods() == mods && self.key == key
    }

    /// "Ctrl+Alt+Spazio".
    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Maiusc".into());
        }
        if self.meta {
            parts.push("Super".into());
        }
        parts.push(key_label(&self.key));
        parts.join("+")
    }
}

/// Readable name of an evdev key.
pub fn key_label(key: &str) -> String {
    let k = key.strip_prefix("KEY_").unwrap_or(key);
    match k {
        "SPACE" => "Spazio".into(),
        "PAUSE" => "Pausa".into(),
        "SCROLLLOCK" => "Bloc Scorr".into(),
        "ENTER" => "Invio".into(),
        "TAB" => "Tab".into(),
        "INSERT" => "Ins".into(),
        "DELETE" => "Canc".into(),
        "HOME" => "Home".into(),
        "END" => "Fine".into(),
        "PAGEUP" => "Pag Su".into(),
        "PAGEDOWN" => "Pag Giù".into(),
        "UP" => "Su".into(),
        "DOWN" => "Giù".into(),
        "LEFT" => "Sinistra".into(),
        "RIGHT" => "Destra".into(),
        _ if k.starts_with("KP") => format!("Tastierino {}", &k[2..]),
        _ => {
            let mut c = k.chars();
            match c.next() {
                Some(f) => f
                    .to_uppercase()
                    .chain(c.flat_map(|c| c.to_lowercase()))
                    .collect(),
                None => key.to_string(),
            }
        }
    }
}

/// Modifier keys cannot be bound on their own.
pub fn is_modifier(key: &str) -> bool {
    matches!(
        key,
        "KEY_LEFTCTRL"
            | "KEY_RIGHTCTRL"
            | "KEY_LEFTALT"
            | "KEY_RIGHTALT"
            | "KEY_LEFTSHIFT"
            | "KEY_RIGHTSHIFT"
            | "KEY_LEFTMETA"
            | "KEY_RIGHTMETA"
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotkeyEntry {
    pub action: Action,
    pub bindings: Vec<Binding>,
}

pub fn defaults() -> Vec<HotkeyEntry> {
    let ca = Mods {
        ctrl: true,
        alt: true,
        ..Mods::default()
    };
    let none = Mods::default();
    vec![
        HotkeyEntry {
            action: Action::ToggleMouse,
            bindings: vec![
                Binding::new(ca, "KEY_SPACE"),
                Binding::new(none, "KEY_PAUSE"),
            ],
        },
        HotkeyEntry {
            action: Action::Reanchor,
            bindings: vec![Binding::new(ca, "KEY_A")],
        },
        HotkeyEntry {
            action: Action::SetSticker,
            bindings: vec![Binding::new(ca, "KEY_S")],
        },
        HotkeyEntry {
            action: Action::ToggleFilter,
            bindings: vec![Binding::new(ca, "KEY_F")],
        },
        HotkeyEntry {
            action: Action::Recenter,
            bindings: Vec::new(),
        },
    ]
}

/// Adds the entries of actions missing from a loaded configuration (for
/// example, actions added in a newer version).
pub fn complete(entries: &mut Vec<HotkeyEntry>) {
    for d in defaults() {
        if !entries.iter().any(|e| e.action == d.action) {
            entries.push(d);
        }
    }
    entries.sort_by_key(|e| Action::ALL.iter().position(|a| *a == e.action));
}

/// The action bound to a key press, if any.
pub fn lookup(entries: &[HotkeyEntry], mods: Mods, key: &str) -> Option<Action> {
    entries
        .iter()
        .find(|e| e.bindings.iter().any(|b| b.matches(mods, key)))
        .map(|e| e.action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_modifiers() {
        let e = defaults();
        let ca = Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        };
        assert_eq!(lookup(&e, ca, "KEY_A"), Some(Action::Reanchor));
        let cas = Mods { shift: true, ..ca };
        assert_eq!(lookup(&e, cas, "KEY_A"), None);
        assert_eq!(
            lookup(&e, Mods::default(), "KEY_PAUSE"),
            Some(Action::ToggleMouse)
        );
        assert_eq!(lookup(&e, Mods::default(), "KEY_A"), None);
    }

    #[test]
    fn labels() {
        let b = Binding::new(
            Mods {
                ctrl: true,
                alt: true,
                ..Mods::default()
            },
            "KEY_SPACE",
        );
        assert_eq!(b.display(), "Ctrl+Alt+Spazio");
        assert_eq!(key_label("KEY_F9"), "F9");
        assert_eq!(key_label("KEY_A"), "A");
    }

    #[test]
    fn completes_missing_actions() {
        let mut e = vec![HotkeyEntry {
            action: Action::Recenter,
            bindings: vec![],
        }];
        complete(&mut e);
        assert_eq!(e.len(), Action::ALL.len());
        assert_eq!(e[0].action, Action::ToggleMouse);
    }
}
