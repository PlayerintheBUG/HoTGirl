//! Global hotkeys: actions, key combinations and their defaults.
//!
//! Keys are read from /dev/input by [`crate::pointer`], so a binding is an
//! evdev key name (`KEY_SPACE`, `KEY_F9`, …) plus the modifiers that must be
//! held, exactly: Ctrl+Alt+A does not fire on Ctrl+Alt+Shift+A.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ToggleMouse,
    Reanchor,
    SetSticker,
    ToggleFilter,
    Recenter,
    /// Held down: the left button is held down (so it can also drag).
    LeftClick,
    RightClick,
    ToggleNod,
}

impl Action {
    pub const ALL: [Action; 8] = [
        Action::ToggleMouse,
        Action::LeftClick,
        Action::RightClick,
        Action::ToggleNod,
        Action::Reanchor,
        Action::SetSticker,
        Action::ToggleFilter,
        Action::Recenter,
    ];

    /// Actions that last as long as the key is held.
    pub fn is_held(self) -> bool {
        matches!(self, Action::LeftClick | Action::RightClick)
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::ToggleMouse => tr("Attiva / disattiva il mouse", "Mouse on / off"),
            Action::Reanchor => tr("Riancora sull'adesivo", "Re-anchor on the sticker"),
            Action::SetSticker => tr("Registra l'adesivo", "Record the sticker"),
            Action::ToggleFilter => tr(
                "Filtro anti-tremolio sì / no",
                "Anti-jitter filter on / off",
            ),
            Action::Recenter => tr(
                "Ricentra (cancella le calibrazioni)",
                "Recenter (clears calibrations)",
            ),
            Action::LeftClick => tr("Clic sinistro", "Left click"),
            Action::RightClick => tr("Clic destro", "Right click"),
            Action::ToggleNod => tr(
                "Clic col cenno della testa sì / no",
                "Head flick click on / off",
            ),
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Action::ToggleMouse => tr(
                "Il cursore segue il naso oppure torna libero.",
                "The cursor follows your nose, or is free again.",
            ),
            Action::Reanchor => tr(
                "Punta l'adesivo e resta fermo un secondo: corregge deriva e scivolamenti.",
                "Point at the sticker and hold still for a second: fixes drift and slipping.",
            ),
            Action::SetSticker => tr(
                "Punta l'adesivo e resta fermo un secondo: diventa il riferimento.",
                "Point at the sticker and hold still for a second: it becomes the reference.",
            ),
            Action::ToggleFilter => tr(
                "Cursore più stabile o più reattivo.",
                "Steadier or more responsive cursor.",
            ),
            Action::Recenter => tr(
                "Nuovo riferimento: poi vanno rifatte le calibrazioni.",
                "New reference: calibrations must then be redone.",
            ),
            Action::LeftClick => tr(
                "Tenuto premuto = tasto tenuto (trascina). Scegli un tasto che non usi: arriva anche al programma in primo piano.",
                "Held = button held (drag). Pick a key you do not use: the program in front receives it too.",
            ),
            Action::RightClick => tr(
                "Come il clic sinistro, col tasto destro.",
                "Like the left click, with the right button.",
            ),
            Action::ToggleNod => tr(
                "Accende o spegne i clic fatti coi cenni della testa.",
                "Turns the clicks made with head flicks on or off.",
            ),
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
            parts.push(tr("Maiusc", "Shift").into());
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
        "SPACE" => tr("Spazio", "Space").into(),
        "PAUSE" => tr("Pausa", "Pause").into(),
        "SCROLLLOCK" => tr("Bloc Scorr", "Scroll Lock").into(),
        "ENTER" => tr("Invio", "Enter").into(),
        "TAB" => "Tab".into(),
        "INSERT" => "Ins".into(),
        "DELETE" => tr("Canc", "Del").into(),
        "HOME" => "Home".into(),
        "END" => tr("Fine", "End").into(),
        "PAGEUP" => tr("Pag Su", "Page Up").into(),
        "PAGEDOWN" => tr("Pag Giù", "Page Down").into(),
        "UP" => tr("Su", "Up").into(),
        "DOWN" => tr("Giù", "Down").into(),
        "LEFT" => tr("Sinistra", "Left").into(),
        "RIGHT" => tr("Destra", "Right").into(),
        _ if k.starts_with("KP") => format!("{} {}", tr("Tastierino", "Keypad"), &k[2..]),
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
        HotkeyEntry {
            action: Action::LeftClick,
            bindings: Vec::new(),
        },
        HotkeyEntry {
            action: Action::RightClick,
            bindings: Vec::new(),
        },
        HotkeyEntry {
            action: Action::ToggleNod,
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
