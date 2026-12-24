//! Installs, updates and removes Lys. The same program stays beside Lys, where it is the uninstaller.
//!
//! `--uninstall` removes Lys. `--update` installs without a question, then opens Lys with what follows `--`.
//! `--quiet` shows nothing and does not open Lys. App stores that start every installer the same way use `/S` for it.
//! `--after <process>` first waits for that process to exit.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod access;
mod app;
#[path = "../../src/colors.rs"]
#[allow(dead_code)]
mod colors;
#[path = "../../src/draw.rs"]
#[allow(dead_code)]
mod draw;
mod engine;
mod files;
mod i18n;
mod install;
#[path = "../../src/motion.rs"]
#[allow(dead_code)]
mod motion;
#[path = "../../src/place.rs"]
mod place;
mod running;
mod window;

use install::{End, Place};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

fn main() {
    let (mut uninstall, mut update, mut quiet, mut after) = (false, false, false, None);
    let mut args = std::env::args().skip(1);
    let mut for_lys = vec![];
    while let Some(x) = args.next() {
        match x.as_str() {
            "--uninstall" => uninstall = true,
            "--update" => update = true,
            "--quiet" | "/S" => quiet = true,
            "--after" => after = args.next().and_then(|x| x.parse().ok()),
            "--" => for_lys.extend(args.by_ref()),
            _ => {}
        }
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    i18n::follow_windows();
    let Some(place) = Place::find() else { std::process::exit(1) };
    // Opened from the folder of Lys, there is only one thing that it can be for.
    let beside = std::env::current_exe().is_ok_and(|me| me == place.dir.join(files::UNINSTALLER));
    uninstall |= beside && !update;
    if !quiet {
        if window::run(place, uninstall, update.then_some(for_lys), after).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if let Some(process) = after {
        running::wait_for(process);
    }
    let end = if uninstall {
        if !running::close(&place.dir, false) {
            std::process::exit(1);
        }
        install::uninstall(&place, false, &|_| {})
    } else if running::any(&place.dir, false) {
        // Another profile is open. The update waits for the next time.
        std::process::exit(1);
    } else {
        install::install(&place, !update, &|_| {}, &false.into())
    };
    if !matches!(end, End::Done | End::Partial(_)) {
        std::process::exit(1);
    }
}
