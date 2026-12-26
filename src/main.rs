#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accessibility;
mod account;
mod app;
mod backup;
mod blocker;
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
mod i18n;
mod import;
mod links;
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
mod taskbar;
mod translate;
mod updates;
mod usage;
mod webtools;
mod window;

fn main() -> windows::core::Result<()> {
    window::run()
}
