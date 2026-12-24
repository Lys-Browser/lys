//! WebView2, which displays the pages of Lys. Windows 11 has it, but some copies of Windows 10 do not.
use crate::install::{Failure, read};
use std::{
    ffi::c_void,
    fs,
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Foundation::Uri,
    Storage::Streams::DataReader,
    Web::Http::{Filters::*, HttpClient},
    Win32::{
        Foundation::{HWND, INVALID_HANDLE_VALUE},
        Security::{Cryptography::*, WinTrust::*},
        System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    },
    core::{HSTRING, PCWSTR, s},
};

/// Small program of Microsoft that downloads and installs the current version, for this user when it has no
/// administrator rights.
const SETUP: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const CLIENT: &str = "Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
/// A slow connection needs time for the 150 MB or so of the engine.
const LIMIT: Duration = Duration::from_secs(30 * 60);

pub fn is_missing() -> bool {
    // A file stands for the engine in tests.
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("LYS_TEST_ENGINE") {
        return !Path::new(&file).exists();
    }
    let places = [
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\"),
        (HKEY_CURRENT_USER, "Software\\"),
    ];
    !places.iter().any(|(root, start)| {
        read(*root, &format!("{start}{CLIENT}"), "pv").is_some_and(|v| !v.is_empty() && v != "0.0.0.0")
    })
}

/// Returns false when the user stopped it. What Microsoft has started then ends on its own.
pub fn install(stop: &AtomicBool) -> Result<bool, Failure> {
    let dir = std::env::temp_dir().join(format!("Lys-engine-{}", std::process::id()));
    let done = fs::create_dir_all(&dir).map_err(|e| Failure::from_io(&e, &dir)).and_then(|()| run(&dir, stop));
    let _ = fs::remove_dir_all(&dir);
    done
}
fn run(dir: &Path, stop: &AtomicBool) -> Result<bool, Failure> {
    let start = Instant::now();
    // Waits for something, unless the user stops it.
    let wait = |ready: &mut dyn FnMut() -> bool| {
        while !ready() {
            if stop.load(Ordering::Relaxed) {
                return Ok(false);
            }
            if start.elapsed() > LIMIT {
                return Err(Failure::Engine);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(true)
    };
    let file = dir.join("MicrosoftEdgeWebview2Setup.exe");
    let to = file.clone();
    let download = std::thread::spawn(move || get(&address()).is_ok_and(|bytes| fs::write(to, bytes).is_ok()));
    if !wait(&mut || download.is_finished())? {
        return Ok(false);
    }
    if !download.join().unwrap_or(false) || !is_from_microsoft(&file) {
        return Err(Failure::Engine);
    }
    let mut setup = Command::new(&file).args(["/silent", "/install"]).spawn().map_err(|_| Failure::Engine)?;
    if !wait(&mut || !matches!(setup.try_wait(), Ok(None)))? {
        return Ok(false);
    }
    if is_missing() { Err(Failure::Engine) } else { Ok(true) }
}
fn address() -> String {
    #[cfg(debug_assertions)]
    if let Ok(address) = std::env::var("LYS_TEST_ENGINE_SETUP") {
        return address;
    }
    SETUP.into()
}

/// Without the cache of Windows, which would give a bad answer again when the user retries.
fn get(url: &str) -> windows::core::Result<Vec<u8>> {
    let filter = HttpBaseProtocolFilter::new()?;
    filter.SetAllowUI(false)?;
    filter.CacheControl()?.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
    filter.CacheControl()?.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
    let answer = HttpClient::Create(&filter)?.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.join()?;
    let buffer = answer.EnsureSuccessStatusCode()?.Content()?.ReadAsBufferAsync()?.join()?;
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

/// Whether Windows trusts the signature of this program, and it is the one of Microsoft.
fn is_from_microsoft(file: &Path) -> bool {
    let name = HSTRING::from(file.as_os_str());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut verify = |data: &mut WINTRUST_DATA| unsafe {
        WinVerifyTrust(HWND(INVALID_HANDLE_VALUE.0), &mut action, data as *mut _ as *mut c_void)
    };
    let trusted = verify(&mut data) == 0;
    let signer = if trusted { unsafe { organization(&data) } } else { None };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    verify(&mut data);
    signer.as_deref() == Some("Microsoft Corporation")
}
/// Who signed a file that has just been verified.
unsafe fn organization(data: &WINTRUST_DATA) -> Option<String> {
    unsafe {
        let signer = WTHelperGetProvSignerFromChain(WTHelperProvDataFromStateData(data.hWVTStateData), 0, false, 0);
        let certificate = WTHelperGetProvCertFromChain(signer, 0).as_ref()?.pCert;
        let mut name = [0u16; 128];
        let kind = Some(s!("2.5.4.10").as_ptr() as *const c_void);
        let size = CertGetNameStringW(certificate, CERT_NAME_ATTR_TYPE, 0, kind, Some(&mut name)) as usize;
        Some(String::from_utf16_lossy(&name[..size.max(1) - 1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusts_only_microsoft() {
        let edge = Path::new("C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe");
        if edge.exists() {
            assert!(is_from_microsoft(edge));
            // One changed byte is enough.
            let copy = std::env::temp_dir().join(format!("lys-setup-edge-{}.exe", std::process::id()));
            let mut bytes = fs::read(edge).unwrap();
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
            fs::write(&copy, bytes).unwrap();
            assert!(!is_from_microsoft(&copy));
            fs::remove_file(copy).unwrap();
        }
        // Not signed, then not there.
        assert!(!is_from_microsoft(&std::env::current_exe().unwrap()));
        assert!(!is_from_microsoft(Path::new("C:\\nothing.exe")));
    }
}
