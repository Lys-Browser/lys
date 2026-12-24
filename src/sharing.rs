//! Ways out of the browser: the share window of Windows, QR codes and sites opened as apps.
use crate::{
    draw,
    store::{self, SiteApp},
};
use serde_json::Value;
use std::{cell::RefCell, path::PathBuf, time::Duration};
use windows::{
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::{TypedEventHandler, Uri},
    Win32::{
        Foundation::HWND,
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
        UI::Shell::{
            FOLDERID_Programs, IDataTransferManagerInterop, KF_FLAG_DEFAULT,
            PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            SHGetKnownFolderPath,
        },
    },
    core::{HSTRING, Result, factory},
};

/// Dark squares of a QR code, row by row, with the number of squares on a side.
pub struct QrCode {
    pub side: usize,
    pub dark: Vec<bool>,
}
/// Nothing when the text is too long to fit.
pub fn qr_code(text: &str) -> Option<QrCode> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = code.size();
    let dark = (0..n).flat_map(|y| (0..n).map(move |x| (x, y))).map(|(x, y)| code.get_module(x, y)).collect();
    Some(QrCode { side: n as usize, dark })
}

thread_local!(
    /// The window of Windows asks for the content after it has opened, so this must live on.
    static SHARED: RefCell<Option<DataTransferManager>> = const { RefCell::new(None) });
/// Opens the share window of Windows.
pub fn share(h: HWND, url: &str, title: &str) -> Result<()> {
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    let manager: DataTransferManager = unsafe { interop.GetForWindow(h)? };
    let (url, title) = (HSTRING::from(url), HSTRING::from(title));
    manager.DataRequested(&TypedEventHandler::new(move |_, g: windows::core::Ref<DataRequestedEventArgs>| {
        let data = g.ok()?.Request()?.Data()?;
        data.Properties()?.SetTitle(&title)?;
        data.SetText(&url)?;
        data.SetWebLink(&Uri::CreateUri(&url)?)
    }))?;
    SHARED.set(Some(manager));
    unsafe { interop.ShowShareUIForWindow(h) }
}

/// Where Windows lists the programs of the user.
pub fn programs() -> Option<PathBuf> {
    // Tests must not fill the Start menu.
    #[cfg(debug_assertions)]
    if let Some(d) = std::env::var_os("LYS_TEST_PROGRAMS") {
        return Some(d.into());
    }
    let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).ok()? };
    Some(crate::engine::take_string(p).into())
}
/// Windows groups the windows of an app under this name.
fn identity(url: &str) -> String {
    format!("Lys.Site.{:016x}", store::hash(url))
}
pub fn app_icon(url: &str) -> PathBuf {
    store::profile_dir().join("icons").join(format!("{:016x}.ico", store::hash(url)))
}
/// Sizes that Windows shows icons in, from the title of a window to the desktop.
const SIDES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
/// Time given to a site to send its icon.
const ICON_WAIT: Duration = Duration::from_secs(6);

/// An icon file can hold PNG pictures as they are.
fn icon_file(pictures: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut v = vec![0, 0, 1, 0, pictures.len() as u8, 0];
    let mut at = 6 + 16 * pictures.len() as u32;
    for png in pictures {
        let side = |at: usize| png.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let (w, h) = (side(16)?, side(20)?);
        if !png.starts_with(b"\x89PNG") || w > 256 || h > 256 {
            return None;
        }
        // 256 is written as 0.
        v.extend([w as u8, h as u8, 0, 0, 1, 0, 32, 0]);
        v.extend((png.len() as u32).to_le_bytes());
        v.extend(at.to_le_bytes());
        at += png.len() as u32;
    }
    v.extend(pictures.concat());
    (!pictures.is_empty()).then_some(v)
}

/// Lists the icons in the head of a page. Phones use the first kind, which is the big one.
pub const LIST_ICONS: &str = "[...document.querySelectorAll('link[rel~=apple-touch-icon],link[rel~=icon]')]\
    .map(l=>({src:l.href,sizes:l.sizes.value||(l.rel.includes('apple')?'180x180':''),type:l.type}))";

/// Addresses of the big icons of a site, the best first, from its page and from its manifest.
fn big_icons(page: &Value, manifest_url: &str, manifest: &Value) -> Vec<String> {
    let mut found = vec![];
    for (base, list) in [(manifest_url, &manifest["icons"]), ("", page)] {
        for icon in list.as_array().into_iter().flatten() {
            let text = |key: &str| icon[key].as_str().unwrap_or_default().to_lowercase();
            let side = text("sizes").split_whitespace().filter_map(|s| s.split_once('x')?.0.parse::<u32>().ok()).max();
            let purpose = text("purpose");
            // Windows cannot read SVG, and the icons with a single color are for the bars of phones.
            let drawn = text("type").contains("svg") || text("src").split(['?', '#']).next().unwrap().ends_with(".svg");
            let Some(side) = side.filter(|s| *s >= 48 && !drawn && purpose != "monochrome") else { continue };
            let Some(src) = icon["src"].as_str().filter(|s| !s.is_empty()) else { continue };
            let address = if base.is_empty() {
                Uri::CreateUri(&HSTRING::from(src))
            } else {
                Uri::CreateWithRelativeUri(&HSTRING::from(base), &HSTRING::from(src))
            };
            let Ok(address) = address.and_then(|u| u.AbsoluteUri()).map(|u| u.to_string()) else { continue };
            if address.starts_with("https://") || store::is_this_computer(&address) {
                // A maskable icon has a wide margin, for phones that cut its edges.
                let masked = !purpose.is_empty() && !purpose.split(' ').any(|p| p == "any");
                let distance = if side >= 256 { side - 256 } else { 10_000 - side };
                found.push(((masked, distance), address));
            }
        }
    }
    found.sort_by_key(|x| x.0);
    found.dedup_by(|a, b| a.1 == b.1);
    found.into_iter().map(|x| x.1).take(4).collect()
}
/// Downloads the big icon of a site, as pictures in every size. Empty when it has none or takes too long.
pub fn site_icon(page: &Value, manifest_url: &str, manifest: &Value) -> Vec<Vec<u8>> {
    let addresses = big_icons(page, manifest_url, manifest);
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // What a site says about the size of its icons may be wrong.
        let read = |url: &String| draw::icons(&crate::updates::get(url).ok()?, &SIDES).ok();
        let icon = addresses.iter().filter_map(read).find(|x| x.0 >= 48);
        let _ = send.send(icon.map(|x| x.1).unwrap_or_default());
    });
    receive.recv_timeout(ICON_WAIT).unwrap_or_default()
}
/// Adds a site to the Start menu, where it opens in a window of its own.
pub fn install_site(url: &str, name: &str, icon: &[Vec<u8>]) -> Result<SiteApp> {
    let name = match store::file_name(name, 60) {
        n if n.is_empty() => crate::window::APP_NAME.to_string(),
        n => n,
    };
    let folder = programs().ok_or_else(windows::core::Error::empty)?;
    let file = store::free_file(&folder, &name, "lnk");
    let exe = std::env::current_exe().unwrap_or_default();
    let picture = icon_file(icon).filter(|v| std::fs::write(app_icon(url), v).is_ok());
    let mut arguments = format!("\"--app={url}\"");
    if std::env::args().any(|a| a == "--profile") {
        arguments = format!("--profile \"{}\" {arguments}", store::profile_dir().display());
    }
    let icon = if picture.is_some() { app_icon(url) } else { exe.clone() };
    crate::place::write_link(&file, &exe, &arguments, &icon, &identity(url))?;
    Ok(SiteApp { url: url.into(), name, file: file.to_string_lossy().into() })
}
pub fn remove_site(app: &SiteApp) {
    // Only what `install_site` wrote.
    if app.file.ends_with(".lnk") {
        let _ = std::fs::remove_file(&app.file);
    }
    let _ = std::fs::remove_file(app_icon(&app.url));
}
/// Gives the window of a site its own button in the taskbar.
pub fn mark_window(h: HWND, url: &str) {
    unsafe {
        if let Ok(p) = SHGetPropertyStoreForWindow::<IPropertyStore>(h) {
            let _ = p.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(identity(url).as_str()));
            let _ = p.Commit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn makes_codes_and_icons() {
        let q = qr_code("https://example.com/").unwrap();
        assert_eq!(q.dark.len(), q.side * q.side);
        // The corner of every code is a dark frame around a light one.
        assert!(q.dark[..7].iter().all(|d| *d) && !q.dark[7] && !q.dark[q.side + 1]);
        assert!(qr_code(&"a".repeat(5000)).is_none());
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0, 32, 0, 0, 0, 48]);
        let icon = icon_file(&[png.clone(), png.clone()]).unwrap();
        assert_eq!((icon[4], icon[6], icon[7], icon.len()), (2, 32, 48, 6 + 32 + 2 * png.len()));
        // The second picture is where the file says.
        assert_eq!(icon[34] as usize, 6 + 32 + png.len());
        assert!(icon_file(&[b"GIF89a".to_vec()]).is_none() && icon_file(&[]).is_none());
    }
    #[test]
    fn finds_the_big_icon_of_a_site() {
        let page = serde_json::json!([
            { "src": "https://a.test/small.png", "sizes": "32x32", "type": "" },
            { "src": "https://a.test/touch.png", "sizes": "180x180", "type": "" },
            { "src": "https://a.test/tab.ico", "sizes": "", "type": "" }]);
        let manifest = serde_json::json!({ "icons": [
            { "src": "i/192.png", "sizes": "192x192" },
            { "src": "/mask.png", "sizes": "256x256", "purpose": "maskable" },
            { "src": "i/512.png?v=2", "sizes": "144x144 512x512", "purpose": "any maskable" },
            { "src": "http://b.test/open.png", "sizes": "256x256" },
            { "src": "i/all.svg", "sizes": "512x512" }] });
        let found = big_icons(&page, "https://a.test/app/manifest.json", &manifest);
        let wanted = ["app/i/512.png?v=2", "app/i/192.png", "touch.png", "mask.png"];
        assert_eq!(found, wanted.map(|x| format!("https://a.test/{x}")));
        assert!(big_icons(&Value::Null, "", &Value::Null).is_empty());
    }
}
