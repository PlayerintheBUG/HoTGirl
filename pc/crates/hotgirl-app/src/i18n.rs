//! Italian / English user interface text.
//!
//! Every string the user sees is written in both languages at the place it
//! is used: `tr("Salva", "Save")`, or `trf!("{n} punti", "{n} points")` for
//! formatted text. The language is process-wide and can change at any time.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_language(code: &str) {
    ENGLISH.store(code == "en", Ordering::Relaxed);
}

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn tr(it: &'static str, en: &'static str) -> &'static str {
    if is_english() {
        en
    } else {
        it
    }
}

/// `format!` in the current language.
#[macro_export]
macro_rules! trf {
    ($it:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_english() {
            format!($en $(, $arg)*)
        } else {
            format!($it $(, $arg)*)
        }
    };
}

pub const LANGUAGES: [(&str, &str); 2] = [("it", "Italiano"), ("en", "English")];
