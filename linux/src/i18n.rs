//! UI strings, one JSON file per language in `locales/`.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

macro_rules! locales { ($($c:literal),*) => { &[$(($c, include_str!(concat!("../../locales/", $c, ".json")))),*] }; }
const LOCALES: &[(&str, &str)] = locales!("fr", "en", "es", "de", "it", "pt", "pl", "ja", "zh", "ko", "ru", "tr", "ar");

/// The texts that name something of the system, by language.
const OWN: &str = include_str!("../locales.json");

const RIGHT_TO_LEFT: [&str; 1] = ["ar"];

thread_local! {
    static STRINGS: RefCell<HashMap<String, String>> = RefCell::default();
    /// Language chosen in the settings, empty to follow the desktop.
    static CHOSEN: Cell<&'static str> = const { Cell::new("") };
}

fn parse(code: &str) -> Option<HashMap<String, String>> {
    let mut v: HashMap<String, String> =
        LOCALES.iter().find(|l| l.0 == code).and_then(|l| serde_json::from_str(l.1).ok())?;
    let own: Option<HashMap<String, HashMap<String, String>>> = serde_json::from_str(OWN).ok();
    v.extend(own.and_then(|mut own| own.remove(code)).unwrap_or_default());
    Some(v)
}

/// Full locale of the desktop, such as `fr-FR`.
pub fn system_locale() -> String {
    let set = |k: &&str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let v = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(set).unwrap_or_default();
    match v.split(['.', '@']).next().unwrap_or_default() {
        "" | "C" | "POSIX" => "en-US".into(),
        s => s.replace('_', "-"),
    }
}

/// An empty code follows the desktop. Falls back to English.
pub fn set_language(code: &str) {
    let sys = system_locale();
    let code = if code.is_empty() { sys.split('-').next().unwrap_or("en") } else { code };
    CHOSEN.set(LOCALES.iter().find(|l| l.0 == code).map_or("en", |l| l.0));
    let t = parse(code).or_else(|| parse("en")).unwrap_or_default();
    STRINGS.with(|x| *x.borrow_mut() = t);
}

/// Whether the language of the app is written from right to left. The interface is then mirrored.
pub fn is_rtl() -> bool {
    RIGHT_TO_LEFT.contains(&CHOSEN.get())
}

/// Code of the language of the app, which is never empty.
pub fn language() -> &'static str {
    CHOSEN.get()
}

/// Language tag passed to the web engine.
pub fn engine_tag(code: &str) -> String {
    match code {
        "" => system_locale(),
        "pt" => "pt-BR".into(),
        "zh" => "zh-CN".into(),
        c => c.into(),
    }
}

pub fn t(key: &str) -> String {
    STRINGS.with(|x| x.borrow().get(key).cloned()).unwrap_or_else(|| key.into())
}

/// The date of today, written in full in the language of the app.
pub fn today() -> String {
    use chrono::Locale::*;
    let (locale, form) = match CHOSEN.get() {
        "ar" => (ar_EG, "%-d %B %Y"),
        "de" => (de_DE, "%A, %-d. %B %Y"),
        "es" => (es_ES, "%A, %-d de %B de %Y"),
        "fr" => (fr_FR, "%A %-d %B %Y"),
        "it" => (it_IT, "%A %-d %B %Y"),
        "ja" => (ja_JP, "%Y年%-m月%-d日"),
        "ko" => (ko_KR, "%Y년 %-m월 %-d일 %A"),
        "pl" => (pl_PL, "%A, %-d %B %Y"),
        "pt" => (pt_BR, "%A, %-d de %B de %Y"),
        "ru" => (ru_RU, "%-d %B %Y г."),
        "tr" => (tr_TR, "%-d %B %Y %A"),
        "zh" => (zh_CN, "%Y年%-m月%-d日"),
        _ => (en_US, "%A, %B %-d, %Y"),
    };
    chrono::Local::now().format_localized(form, locale).to_string()
}
/// Whether the current language writes `3,5` and not `3.5`.
pub fn decimal_comma() -> bool {
    t("decimal_mark") == ","
}

pub fn all() -> HashMap<String, String> {
    STRINGS.with(|x| x.borrow().clone())
}

pub fn available() -> Vec<(String, String)> {
    LOCALES
        .iter()
        .map(|(c, _)| (c.to_string(), parse(c).and_then(|m| m.get("_name").cloned()).unwrap_or_default()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_locales_are_complete() {
        let mut fr: Vec<_> = parse("fr").unwrap().into_keys().collect();
        fr.sort();
        for (c, _) in LOCALES {
            let m = parse(c).unwrap();
            assert!(m.values().all(|v| !v.trim().is_empty()), "{c}");
            let mut k: Vec<_> = m.into_keys().collect();
            k.sort();
            assert_eq!(k, fr, "{c}");
        }
    }
}
