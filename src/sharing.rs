//! Ways out of the browser: the share window of Windows, QR codes and sites opened as apps.
use crate::store::{self, SiteApp};
use std::{cell::RefCell, path::PathBuf};
use windows::{
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::{TypedEventHandler, Uri},
    Win32::{
        Foundation::HWND,
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::Com::StructuredStorage::PROPVARIANT,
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
/// An icon file can hold a PNG picture as it is.
fn icon_file(png: &[u8]) -> Option<Vec<u8>> {
    let side = |at: usize| png.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (side(16)?, side(20)?);
    if !png.starts_with(b"\x89PNG") || w > 256 || h > 256 {
        return None;
    }
    let mut v = vec![0, 0, 1, 0, 1, 0, w as u8, h as u8, 0, 0, 1, 0, 32, 0];
    v.extend((png.len() as u32).to_le_bytes());
    v.extend(22u32.to_le_bytes());
    v.extend(png);
    Some(v)
}
/// Adds a site to the Start menu, where it opens in a window of its own.
pub fn install_site(url: &str, name: &str, icon: &[u8]) -> Result<SiteApp> {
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
        let icon = icon_file(&png).unwrap();
        assert_eq!((icon[6], icon[7], icon.len()), (32, 48, 22 + png.len()));
        assert!(icon_file(b"GIF89a").is_none());
    }
}
