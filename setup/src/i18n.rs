//! Texts of the installer, one JSON file per language in `setup/locales/`. They follow the language of Windows.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};
use windows::Win32::Globalization::GetUserDefaultLocaleName;

macro_rules! locales { ($($c:literal),*) => { &[$(($c, include_str!(concat!("../locales/", $c, ".json")))),*] }; }
pub const LOCALES: &[(&str, &str)] =
    locales!("fr", "en", "es", "de", "it", "pt", "pl", "ja", "zh", "ko", "ru", "tr", "ar");

thread_local! {
    static STRINGS: RefCell<HashMap<String, String>> = RefCell::default();
    static RIGHT_TO_LEFT: Cell<bool> = const { Cell::new(false) };
}

fn parse(code: &str) -> Option<HashMap<String, String>> {
    LOCALES.iter().find(|l| l.0 == code).and_then(|l| serde_json::from_str(l.1).ok())
}
/// Falls back to English.
pub fn follow_windows() {
    let mut name = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut name) };
    let name = String::from_utf16_lossy(&name[..(n.max(1) - 1) as usize]);
    let test = std::env::var("LYS_TEST_LANGUAGE").ok().filter(|_| cfg!(debug_assertions));
    set_language(test.as_deref().or(name.split('-').next()).unwrap_or("en"));
}
pub fn set_language(code: &str) {
    RIGHT_TO_LEFT.set(code == "ar");
    STRINGS.set(parse(code).or_else(|| parse("en")).unwrap_or_default());
}
/// The window is then mirrored.
pub fn is_rtl() -> bool {
    RIGHT_TO_LEFT.get()
}
pub fn t(key: &str) -> String {
    STRINGS.with_borrow(|x| x.get(key).cloned()).unwrap_or_else(|| key.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_locales_are_complete() {
        let fr = parse("fr").unwrap();
        for (code, _) in LOCALES {
            let m = parse(code).unwrap();
            assert_eq!(m.len(), fr.len(), "{code}");
            for (key, text) in &fr {
                let other = m.get(key).unwrap_or_else(|| panic!("{code}: {key}"));
                assert!(!other.trim().is_empty(), "{code}: {key}");
                for hole in ["{0}", "{1}"] {
                    assert_eq!(text.contains(hole), other.contains(hole), "{code}: {key}");
                }
            }
        }
    }
}
