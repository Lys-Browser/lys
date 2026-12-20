//! Copies of Lys that run from the folder of the installer, which must close before their file changes.
use crate::{files::BROWSER, place::QUIT};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            ProcessStatus::K32EnumProcesses,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::*,
    },
    core::PWSTR,
};

/// What Lys needs to send its last changes to the server and to stop its engine.
const PATIENCE: Duration = Duration::from_secs(15);

fn path_of(process: u32) -> Option<String> {
    let (mut path, mut n) = ([0u16; 1024], 1024);
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        read.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..n as usize]))
}
/// With `everywhere`, also the copies that were not installed, because they use the same data.
fn list(dir: &Path, everywhere: bool) -> Vec<u32> {
    let exe = dir.join(BROWSER).to_string_lossy().to_lowercase();
    let (mut all, mut size) = (vec![0u32; 8192], 0);
    let read = unsafe { K32EnumProcesses(all.as_mut_ptr(), (all.len() * 4) as u32, &mut size) };
    all.truncate(if read.as_bool() { size as usize / 4 } else { 0 });
    all.retain(|p| path_of(*p).is_some_and(|path| path.to_lowercase() == exe));
    if everywhere {
        all.extend(hubs().into_iter().map(|(_, process)| process));
    }
    all
}
pub fn any(dir: &Path, everywhere: bool) -> bool {
    !list(dir, everywhere).is_empty()
}

/// Asks every copy to close, one for each profile, and waits. Lys may have a question for the user first.
pub fn close(dir: &Path, everywhere: bool) -> bool {
    let start = Instant::now();
    let mut asked = vec![];
    loop {
        let running = list(dir, everywhere);
        if running.is_empty() {
            return true;
        }
        for (window, process) in hubs() {
            if running.contains(&process) && !asked.contains(&process) {
                asked.push(process);
                let request = COPYDATASTRUCT { dwData: QUIT, ..Default::default() };
                let request = LPARAM(&request as *const _ as isize);
                unsafe { SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), request, SMTO_NORMAL, 5000, None) };
            }
        }
        if start.elapsed() > PATIENCE {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
/// The hidden window of each copy of Lys, which receives the requests of the others.
fn hubs() -> Vec<(HWND, u32)> {
    let (mut v, mut last) = (vec![], None);
    unsafe {
        while let Ok(h) = FindWindowExW(Some(HWND_MESSAGE), last, None, None) {
            let mut class = [0u16; 64];
            let n = GetClassNameW(h, &mut class);
            if String::from_utf16_lossy(&class[..n.max(0) as usize]).starts_with("Lys-") {
                let mut process = 0;
                GetWindowThreadProcessId(h, Some(&mut process));
                v.push((h, process));
            }
            last = Some(h);
        }
    }
    v
}

/// Waits for the process that started this one.
pub fn wait_for(process: u32) {
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(p, PATIENCE.as_millis() as u32);
            let _ = CloseHandle(p);
        }
    }
}
