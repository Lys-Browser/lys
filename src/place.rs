//! What Lys writes in Windows. The browser and its installer share this file.
use std::path::Path;
use windows::{
    Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, StructuredStorage::PROPVARIANT},
            Registry::{HKEY, REG_SZ, RegSetKeyValueW},
        },
        UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
    },
    core::{HSTRING, Interface, PCWSTR, Result},
};

/// Name that Windows groups the windows, the notifications and the pin of Lys under.
pub const ID: &str = "Lys.Browser";
/// Name of the links and files of Lys in the registry.
pub const KIND: &str = "LysHTML";
pub const CLIENT: &str = "Software\\Clients\\StartMenuInternet\\Lys";
pub const FILES: [&str; 3] = [".htm", ".html", ".pdf"];
/// Request to a running copy, in `COPYDATASTRUCT::dwData`: closes it, and the next start opens the same windows.
pub const QUIT: usize = 2;

/// Writes a text in the registry. The name is empty for the default value of the key.
pub fn set(root: HKEY, key: &str, name: &str, value: &str) -> Result<()> {
    let value = HSTRING::from(value);
    let size = (value.len() as u32 + 1) * 2;
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let name = if name.is_empty() { PCWSTR::null() } else { PCWSTR(name.as_ptr()) };
    unsafe { RegSetKeyValueW(root, &key, name, REG_SZ.0, Some(value.as_ptr().cast()), size).ok() }
}
/// Adds Lys to the browsers that Windows can use.
pub fn register(root: HKEY, exe: &Path) -> Result<()> {
    let exe = exe.display();
    // What follows the dashes is never read as an option.
    let (icon, open) = (format!("{exe},0"), format!("\"{exe}\" -- \"%1\""));
    let (kind, abilities) = (format!("Software\\Classes\\{KIND}"), format!("{CLIENT}\\Capabilities"));
    let set = |key: &str, name: &str, value: &str| set(root, key, name, value);
    set(&kind, "", "Lys Document")?;
    set(&format!("{kind}\\Application"), "ApplicationName", "Lys")?;
    set(&format!("{kind}\\Application"), "ApplicationIcon", &icon)?;
    set(&format!("{kind}\\DefaultIcon"), "", &icon)?;
    set(&format!("{kind}\\shell\\open\\command"), "", &open)?;
    set(CLIENT, "", "Lys")?;
    set(&format!("{CLIENT}\\DefaultIcon"), "", &icon)?;
    set(&format!("{CLIENT}\\shell\\open\\command"), "", &format!("\"{exe}\""))?;
    set(&abilities, "ApplicationName", "Lys")?;
    set(&abilities, "ApplicationDescription", "Lys web browser")?;
    set(&abilities, "ApplicationIcon", &icon)?;
    set(&format!("{abilities}\\StartMenu"), "StartMenuInternet", "Lys")?;
    for link in ["http", "https"] {
        set(&format!("{abilities}\\URLAssociations"), link, KIND)?;
    }
    for file in FILES {
        set(&format!("{abilities}\\FileAssociations"), file, KIND)?;
        set(&format!("Software\\Classes\\{file}\\OpenWithProgids"), KIND, "")?;
    }
    set("Software\\RegisteredApplications", "Lys", &abilities)
}

/// Writes a shortcut whose windows Windows groups under the name `id`.
pub fn write_link(file: &Path, exe: &Path, arguments: &str, icon: &Path, id: &str) -> Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.SetArguments(&HSTRING::from(arguments))?;
        link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
        let properties: IPropertyStore = link.cast()?;
        properties.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(id))?;
        properties.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_os_str()), true)
    }
}
