//! Ways out of the browser: messages, QR codes and sites opened as apps.
use crate::{
    desktop, draw, http, place,
    store::{self, SiteApp},
};
use serde_json::Value;
use std::{io, path::PathBuf, time::Duration};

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

/// Opens a message with the address in it. Desktops have no common window to share something.
pub fn share(url: &str, title: &str) -> bool {
    let part = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20");
    let link = format!("mailto:?subject={}&body={}", part(title), part(url));
    crate::window::is_test("share", &link) || desktop::open(&link)
}

/// The desktop groups the windows of an app under this name.
pub fn identity(url: &str) -> String {
    format!("lys-site-{:016x}", store::hash(url))
}
pub fn app_icon(url: &str) -> PathBuf {
    store::profile_dir().join("icons").join(format!("{:016x}.png", store::hash(url)))
}
/// The desktop makes the smaller ones itself.
const SIDES: [u32; 1] = [256];
/// Time given to a site to send its icon.
const ICON_WAIT: Duration = Duration::from_secs(6);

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
            // SVG pictures cannot be read here, and the icons with a single color are for the bars of phones.
            let drawn = text("type").contains("svg") || text("src").split(['?', '#']).next().unwrap().ends_with(".svg");
            let Some(side) = side.filter(|s| *s >= 48 && !drawn && purpose != "monochrome") else { continue };
            let Some(src) = icon["src"].as_str().filter(|s| !s.is_empty()) else { continue };
            let address =
                if base.is_empty() { url::Url::parse(src) } else { url::Url::parse(base).and_then(|b| b.join(src)) };
            let Ok(address) = address.map(String::from) else { continue };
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
        // What a site says about the size of its icons may be wrong.
        let read = |url: &String| draw::icons(&http::get(url)?.body, &SIDES).ok();
        let icon = addresses.iter().filter_map(read).find(|x| x.0 >= 48);
        let _ = send.send(icon.map(|x| x.1).unwrap_or_default());
    });
    receive.recv_timeout(ICON_WAIT).unwrap_or_default()
}
/// Adds a site to the list of apps, where it opens in a window of its own.
pub fn install_site(url: &str, name: &str, icon: &[Vec<u8>]) -> io::Result<SiteApp> {
    let name = match store::file_name(name, 60) {
        n if n.is_empty() => crate::window::APP_NAME.to_string(),
        n => n,
    };
    let file = place::programs().join(format!("{}.desktop", identity(url)));
    let exe = std::env::current_exe()?;
    let picture = icon.first().filter(|v| std::fs::write(app_icon(url), v).is_ok());
    let mut arguments = vec![];
    if std::env::args().any(|a| a == "--profile") {
        arguments.extend(["--profile".to_string(), store::profile_dir().to_string_lossy().into()]);
    }
    arguments.push(format!("--app={url}"));
    let icon = if picture.is_some() { app_icon(url) } else { store::profile_dir().join("lys.png") };
    let class = identity(url);
    let e = place::Entry {
        name: &name,
        arguments: &arguments,
        icon: &icon,
        class: &class,
        more: vec![],
        is_browser: false,
    };
    place::write_entry(&file, &exe, &e)?;
    Ok(SiteApp { url: url.into(), name, file: file.to_string_lossy().into() })
}
pub fn remove_site(app: &SiteApp) {
    // Only what `install_site` wrote.
    if app.file.ends_with(".desktop") {
        let _ = std::fs::remove_file(&app.file);
    }
    let _ = std::fs::remove_file(app_icon(&app.url));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn makes_codes() {
        let q = qr_code("https://example.com/").unwrap();
        assert_eq!(q.dark.len(), q.side * q.side);
        // The corner of every code is a dark frame around a light one.
        assert!(q.dark[..7].iter().all(|d| *d) && !q.dark[7] && !q.dark[q.side + 1]);
        assert!(qr_code(&"a".repeat(5000)).is_none());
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
