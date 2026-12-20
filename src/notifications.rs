//! Notifications of the sites, shown by Windows. The engine would show them under its own name.
use crate::{
    app::{Event, post_for},
    i18n::t,
    place::ID,
    store, window,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Notification;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{IReference, PropertyValue, TypedEventHandler},
    UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager},
    Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
    core::{HSTRING, IInspectable, Interface, Ref, Result},
};

thread_local! {
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    /// Those of the last files, for the same reason as `Shown`.
    static DOWNLOADS: RefCell<VecDeque<ToastNotification>> = const { RefCell::new(VecDeque::new()) };
}

/// A notification on screen or in the list of Windows. Clicks no longer arrive once it is dropped.
pub struct Shown {
    pub id: u64,
    toast: ToastNotification,
    site: ICoreWebView2Notification,
}
pub struct Message {
    pub title: String,
    pub body: String,
    /// Address of the site that sent it.
    pub origin: String,
    /// A notification with the same tag replaces the previous one.
    pub tag: String,
    pub site: ICoreWebView2Notification,
}

/// Gives Windows the name and the picture to show.
fn register() -> Result<()> {
    let picture = store::profile_dir().join("lys.png");
    if !picture.is_file() {
        let _ = std::fs::write(&picture, include_bytes!("../assets/lys.png"));
    }
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{ID}"));
    for (name, value) in [("DisplayName", HSTRING::from("Lys")), ("IconUri", HSTRING::from(picture.as_os_str()))] {
        let size = (value.len() as u32 + 1) * 2;
        let name = HSTRING::from(name);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, REG_SZ.0, Some(value.as_ptr().cast()), size) }.ok()?;
    }
    Ok(())
}
fn escape(text: &str) -> String {
    let allowed = |c: &char| *c >= ' ' || *c == '\n';
    let text: String = text.chars().filter(allowed).take(500).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Nothing of a private window may stay in the list of Windows.
fn expire(toast: &ToastNotification) -> Result<()> {
    let ticks = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let end = windows::Foundation::DateTime { UniversalTime: (ticks / 100) as i64 + 116_444_736_300_000_000 };
    toast.SetExpirationTime(&PropertyValue::CreateDateTime(end)?.cast::<IReference<_>>()?)
}

/// Says that a file is ready, with buttons to open it and to see its folder.
pub fn download_ended(path: &str, name: &str, private: bool) -> Result<()> {
    if window::is_test("notification", path) {
        return Ok(());
    }
    if !REGISTERED.replace(true) {
        register()?;
    }
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast launch=\"show\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
         <actions><action content=\"{}\" arguments=\"open\"/><action content=\"{}\" arguments=\"show\"/></actions>\
         <audio silent=\"true\"/></toast>",
        escape(&t("download_ended")),
        escape(name),
        escape(&t("open")),
        escape(&t("show_in_folder")),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    if private {
        expire(&toast)?;
    }
    let path = path.to_string();
    toast.Activated(&TypedEventHandler::new(move |_, answer: Ref<IInspectable>| {
        let chosen = answer.ok()?.cast::<ToastActivatedEventArgs>()?.Arguments()?;
        window::download_clicked(path.clone(), chosen == "open");
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?.Show(&toast)?;
    DOWNLOADS.with_borrow_mut(|v| {
        v.push_back(toast);
        if v.len() > 20 {
            v.pop_front();
        }
    });
    Ok(())
}

/// Says that another computer has sent a tab. A click shows it.
pub fn tab_received(title: &str, tab: u64) -> Result<()> {
    if window::is_test("sent", title) {
        return Ok(());
    }
    if !REGISTERED.replace(true) {
        register()?;
    }
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
         <audio silent=\"true\"/></toast>",
        escape(&t("tab_received")),
        escape(title),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.Activated(&TypedEventHandler::new(move |_, _: Ref<IInspectable>| {
        window::sent_clicked(tab);
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?.Show(&toast)?;
    DOWNLOADS.with_borrow_mut(|v| v.push_back(toast));
    Ok(())
}

/// Shows a notification. `id` comes back in `NotificationClicked` and `NotificationClosed`, sent to the window of `tab`.
pub fn show(id: u64, tab: u64, m: Message, private: bool) -> Result<Shown> {
    if !REGISTERED.replace(true) {
        register()?;
    }
    let icon = store::icon_path(&m.origin);
    let icon = if icon.is_file() && !private {
        format!("<image placement=\"appLogoOverride\" src=\"{}\"/>", escape(&icon.to_string_lossy()))
    } else {
        String::new()
    };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template=\"ToastGeneric\">{icon}<text>{}</text><text>{}</text>\
         <text placement=\"attribution\">{}</text></binding></visual></toast>",
        escape(&m.title),
        escape(&m.body),
        escape(store::host(&m.origin)),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    if !m.tag.is_empty() {
        let name = store::hash(&format!("{} {}", m.origin, m.tag));
        toast.SetTag(&HSTRING::from(format!("{name:016x}")))?;
    }
    if private {
        expire(&toast)?;
    }
    // Windows calls these from another thread.
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        window::notification_answered(tab, id, true);
        Ok(())
    }))?;
    toast.Dismissed(&TypedEventHandler::new(move |_, _| {
        window::notification_answered(tab, id, false);
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?.Show(&toast)?;
    unsafe {
        m.site.ReportShown()?;
        let closed = webview2_com::NotificationCloseRequestedEventHandler::create(Box::new(move |_, _| {
            post_for(tab, Event::NotificationWithdrawn(id));
            Ok(())
        }));
        m.site.add_CloseRequested(&closed, &mut 0)?;
    }
    Ok(Shown { id, toast, site: m.site })
}
impl Shown {
    pub fn clicked(&self) {
        let _ = unsafe { self.site.ReportClicked() };
    }
    pub fn closed(&self) {
        let _ = unsafe { self.site.ReportClosed() };
    }
    /// Asked by the site itself.
    pub fn withdraw(&self) {
        if let Ok(n) = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID)) {
            let _ = n.Hide(&self.toast);
        }
    }
}
/// Called when Lys closes: nobody could answer a click any more.
pub fn clear() {
    if !REGISTERED.get() {
        return;
    }
    if let Ok(h) = ToastNotificationManager::History() {
        let _ = h.ClearWithId(&HSTRING::from(ID));
    }
}
