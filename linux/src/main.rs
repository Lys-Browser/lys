//! Lys for Linux. The windows and their bars are drawn here, and Chromium shows the pages.
//! Chromium has the main thread, and the windows have one of their own.

mod accessibility;
mod account;
mod app;
mod backup;
mod blocker;
mod bus;
mod calculator;
mod census;
mod colors;
mod crx;
mod crypto;
mod desktop;
mod draw;
mod engine;
mod engine_files;
mod extensions;
mod feeds;
mod field;
mod http;
mod i18n;
mod icons;
mod import;
mod keys;
mod links;
mod menu;
mod motion;
mod notifications;
mod passwords;
mod pdf;
mod place;
mod profiles;
mod sharing;
mod shortcuts;
mod sqlite;
mod store;
mod sync;
mod translate;
mod updates;
mod usage;
mod webtools;
mod window;
mod x11;

fn main() {
    if let Some(code) = updates::run_as_root() {
        std::process::exit(code);
    }
    if let Some(code) = engine::run_helper() {
        std::process::exit(code);
    }
    let r = window::Request::read(std::env::args().skip(1));
    if let Some(id) = r.after {
        window::wait_for_exit(id);
    }
    // One instance per profile. A second launch gives its request to the first.
    let is_open = window::is_profile_open(store::profile_dir());
    if r.quit && !is_open {
        return;
    }
    let mut first_run = false;
    if !is_open {
        if !store::erase_if_requested() {
            i18n::set_language("");
            return window::show_error(&i18n::t("erase_failed"));
        }
        engine_files::clear_marked();
        backup::restore_if_requested();
        first_run = store::is_new_profile();
        if profiles::current().is_empty() {
            i18n::set_language("");
            desktop::claim_name(first_run);
        }
    }
    let s: store::Session = store::load("session.json").unwrap_or_default();
    if !is_open {
        engine_files::mark(&s.settings.clear_on_close);
        engine_files::prepare(&s.settings);
    }
    if let Err(e) = x11::connect() {
        eprintln!("{}: {e}", window::APP_NAME);
        std::process::exit(1);
    }
    let settings = &s.settings;
    let own_cookies = settings.other_cookies == "all";
    let mut arguments = engine_files::arguments(settings);
    if bus::has_reader() {
        // Chromium only describes its pages when it starts that way.
        arguments.push("--force-renderer-accessibility".into());
    }
    if !engine::prepare(&i18n::engine_tag(&settings.language), &settings.spelling, arguments, own_cookies) {
        std::process::exit(engine::exit_code());
    }
    let ui = std::thread::spawn(move || {
        if let Err(e) = window::run(r, s, first_run) {
            eprintln!("{}: {e}", window::APP_NAME);
        }
        engine::quit();
    });
    engine::run();
    let _ = ui.join();
    engine_files::clear_marked();
}
