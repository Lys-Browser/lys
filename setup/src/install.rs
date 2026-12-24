//! Installs, repairs, updates and removes Lys, for the current user of Windows only.
use crate::{
    engine,
    files::{self, BROWSER, Stop, UNINSTALLER},
    place::{self, CLIENT, FILES, ID, KIND, set},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::MAX_PATH,
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READWRITE},
            Registry::*,
        },
        UI::Shell::{PropertiesSystem::IPropertyStore, *},
    },
    core::{GUID, HSTRING, Interface, PWSTR, Result},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const HOME: &str = "https://github.com/Lys-Browser/lys";
/// Entry in the list of apps of Windows.
const ENTRY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Lys";

#[derive(Clone, Debug)]
pub enum Failure {
    DiskFull,
    /// Windows or an antivirus refused this file.
    Blocked(PathBuf),
    /// Another program has this file open.
    Busy(PathBuf),
    /// WebView2 was missing, and could not be installed.
    Engine,
    Other(String),
}
impl Failure {
    pub fn from_io(e: &io::Error, file: &Path) -> Self {
        match e.raw_os_error() {
            Some(39 | 112) => Failure::DiskFull,
            Some(5 | 225 | 226) => Failure::Blocked(file.into()),
            Some(32 | 33 | 1175..=1177) => Failure::Busy(file.into()),
            _ => Failure::Other(format!("{}: {e}", file.display())),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    /// WebView2, when it is missing.
    Engine,
    Files,
    /// Start menu and desktop.
    Links,
    /// List of apps and list of browsers.
    Windows,
    Data,
}
pub enum News {
    Step(Step),
    /// From 0 to 1, for the whole work.
    Share(f32),
    /// It is too late to stop.
    Committed,
    /// Whether every copy of Lys has closed.
    Closed(bool),
    Ended(End),
}
#[derive(Debug)]
pub enum End {
    Done,
    /// Lys works, but these steps failed.
    Partial(Vec<Step>),
    Stopped,
    Failed(Failure),
}

/// Where Lys goes.
#[derive(Clone)]
pub struct Place {
    pub dir: PathBuf,
    data: PathBuf,
    programs: PathBuf,
    desktop: PathBuf,
    /// Pins of the taskbar.
    pins: PathBuf,
    keys: Keys,
}
#[derive(Clone, Copy)]
struct Keys(HKEY);
// A key can be used from any thread.
unsafe impl Send for Keys {}

impl Place {
    pub fn find() -> Option<Self> {
        let folder = |id: &GUID| unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as _));
            path.map(PathBuf::from)
        };
        // Tests have folders and a registry of their own.
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("LYS_TEST_ROOT") {
            return Self::for_tests(Path::new(&root));
        }
        let local = folder(&FOLDERID_LocalAppData)?;
        Some(Place {
            dir: local.join("Programs\\Lys"),
            data: local.join("Lys"),
            programs: folder(&FOLDERID_Programs)?,
            desktop: folder(&FOLDERID_Desktop)?,
            pins: folder(&FOLDERID_RoamingAppData)?
                .join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar"),
            keys: Keys(HKEY_CURRENT_USER),
        })
    }
    #[cfg(debug_assertions)]
    pub fn for_tests(root: &Path) -> Option<Self> {
        let sub = |name: &str| {
            let d = root.join(name);
            fs::create_dir_all(&d).ok().map(|_| d)
        };
        let (mut key, file) = (HKEY::default(), HSTRING::from(root.join("keys").as_os_str()));
        unsafe { RegLoadAppKeyW(&file, &mut key, KEY_ALL_ACCESS.0, 0, None) }.ok().ok()?;
        Some(Place {
            dir: root.join("Programs\\Lys"),
            data: root.join("Lys"),
            programs: sub("start menu")?,
            desktop: sub("desktop")?,
            pins: sub("pins")?,
            keys: Keys(key),
        })
    }
    fn is_real(&self) -> bool {
        self.keys.0 == HKEY_CURRENT_USER
    }
    pub fn browser(&self) -> PathBuf {
        self.dir.join(BROWSER)
    }
    /// Version that is installed.
    pub fn installed(&self) -> Option<String> {
        read(self.keys.0, ENTRY, "DisplayVersion").filter(|_| self.browser().is_file())
    }
    /// Opens Lys, with the arguments of the copy that asked for the update.
    pub fn open(&self, arguments: &[String]) {
        let mut lys = std::process::Command::new(self.browser());
        // Tests must not open the profile of the user.
        if !self.is_real() {
            lys.arg("--profile").arg(&self.data);
        }
        let _ = lys.args(arguments).spawn();
    }
}

pub fn read(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (mut text, mut size) = ([0u16; 512], 1024);
    let data = Some(text.as_mut_ptr().cast());
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    unsafe { RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, data, Some(&mut size)) }.ok().ok()?;
    Some(String::from_utf16_lossy(&text[..(size as usize / 2).max(1) - 1]))
}
/// Compares versions such as `1.10.2`.
pub fn number(version: &str) -> Vec<u32> {
    version.split('.').map(|x| x.parse().unwrap_or(0)).collect()
}

/// `fresh` also adds what the user may have removed on purpose since the last time.
pub fn install(place: &Place, fresh: bool, say: &dyn Fn(News), stop: &AtomicBool) -> End {
    // First, because Lys is of no use without it: if it fails, nothing is left half done.
    if engine::is_missing() {
        say(News::Step(Step::Engine));
        match engine::install(stop) {
            Ok(true) => {}
            Ok(false) => return End::Stopped,
            Err(f) => return End::Failed(f),
        }
    }
    say(News::Step(Step::Files));
    // Tests need time to stop it.
    let slow = cfg!(debug_assertions) && std::env::var_os("LYS_TEST_SLOW").is_some();
    let share = |x| {
        say(News::Share(x * 0.8));
        if slow {
            std::thread::sleep(Duration::from_millis(150));
        }
    };
    match files::unpack(&place.dir, share, stop) {
        Err(Stop::Asked) => {
            let _ = fs::remove_dir(&place.dir);
            return End::Stopped;
        }
        Err(Stop::Failed(f)) => return End::Failed(f),
        Ok(()) => {}
    }
    say(News::Committed);
    if let Err(f) = files::swap(&place.dir) {
        return End::Failed(f);
    }
    let missed = finish(place, &[Step::Links, Step::Windows], fresh, say);
    if missed.is_empty() { End::Done } else { End::Partial(missed) }
}
/// What comes after the files. Returns the steps that failed.
pub fn finish(place: &Place, steps: &[Step], fresh: bool, say: &dyn Fn(News)) -> Vec<Step> {
    let mut missed = vec![];
    for (i, step) in steps.iter().enumerate() {
        say(News::Step(*step));
        let done = match step {
            Step::Links => add_links(place, fresh),
            _ => add_to_windows(place),
        };
        if done.is_err() {
            missed.push(*step);
        }
        say(News::Share(0.8 + 0.2 * (i + 1) as f32 / steps.len() as f32));
    }
    if place.is_real() {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
    missed
}

/// With `data`, what the user did with Lys goes away too.
pub fn uninstall(place: &Place, data: bool, say: &dyn Fn(News)) -> End {
    say(News::Committed);
    // The entry in the list of apps goes last, so that the user can try again from there if a file resists.
    say(News::Step(Step::Files));
    if let Err(f) = fs::remove_file(place.browser())
        && f.kind() != io::ErrorKind::NotFound
    {
        return End::Failed(Failure::from_io(&f, &place.browser()));
    }
    say(News::Share(0.3));
    if data {
        say(News::Step(Step::Data));
        // The engine needs a moment to let go of its files.
        for left in (0..40).rev() {
            match fs::remove_dir_all(&place.data) {
                Err(e) if e.kind() != io::ErrorKind::NotFound && left == 0 => {
                    return End::Failed(Failure::from_io(&e, &place.data));
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(250)),
                _ => break,
            }
        }
    }
    say(News::Share(0.6));
    say(News::Step(Step::Links));
    remove_links(place);
    say(News::Share(0.8));
    if let Err(f) = files::remove(&place.dir) {
        return End::Failed(f);
    }
    say(News::Step(Step::Windows));
    remove_from_windows(place);
    say(News::Share(1.0));
    End::Done
}

// Shortcuts
fn add_links(place: &Place, fresh: bool) -> Result<()> {
    let exe = place.browser();
    // A copy that was not installed made shortcuts and pins of its own. They now open this one.
    for folder in [&place.programs, &place.desktop, &place.pins] {
        for file in links(folder) {
            let _ = retarget(&file, &exe);
        }
    }
    let write = |folder: &Path| place::write_link(&folder.join("Lys.lnk"), &exe, "", &exe, ID);
    if fresh {
        write(&place.desktop)?;
    }
    write(&place.programs)
}
fn remove_links(place: &Place) {
    if place.is_real() {
        let _ = unpin(&place.programs.join("Lys.lnk"));
    }
    for folder in [&place.programs, &place.desktop] {
        for file in links(folder).into_iter().filter(|f| open_link(f).is_ok_and(|l| l.2.starts_with("Lys."))) {
            let _ = fs::remove_file(file);
        }
    }
}
fn links(folder: &Path) -> Vec<PathBuf> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    files.filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))).collect()
}
/// The shortcut, its program, and the name that Windows groups its windows under.
fn open_link(file: &Path) -> Result<(IShellLinkW, PathBuf, String)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(file.as_os_str()), STGM_READWRITE)?;
        let mut path = [0u16; MAX_PATH as usize];
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        let end = path.iter().position(|c| *c == 0).unwrap_or(path.len());
        let id = link.cast::<IPropertyStore>()?.GetValue(&PKEY_AppUserModel_ID)?.to_string();
        Ok((link, String::from_utf16_lossy(&path[..end]).into(), id))
    }
}
/// Lys and the sites that it installed keep their arguments and their names.
fn retarget(file: &Path, exe: &Path) -> Result<()> {
    let (link, old, id) = open_link(file)?;
    if !id.starts_with("Lys.") || old == exe {
        return Ok(());
    }
    unsafe {
        let (mut icon, mut index) = ([0u16; MAX_PATH as usize], 0);
        link.GetIconLocation(&mut icon, &mut index)?;
        let icon = PWSTR(icon.as_mut_ptr()).to_string().unwrap_or_default();
        if Path::new(&icon) == old {
            link.SetIconLocation(&HSTRING::from(exe.as_os_str()), index)?;
        }
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_os_str()), true)
    }
}
/// Takes Lys off the taskbar, where its button would no longer open anything.
fn unpin(file: &Path) -> Result<()> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None)?;
        let pins: IStartMenuPinnedList = CoCreateInstance(&StartMenuPin, None, CLSCTX_INPROC_SERVER)?;
        pins.RemoveFromList(&item)
    }
}

// Registry
fn add_to_windows(place: &Place) -> Result<()> {
    let (root, exe, dir) = (place.keys.0, place.browser(), place.dir.display().to_string());
    place::register(root, &exe)?;
    let uninstaller = format!("\"{}\" --uninstall", place.dir.join(UNINSTALLER).display());
    let set = |name: &str, value: &str| set(root, ENTRY, name, value);
    set("DisplayName", "Lys")?;
    set("DisplayVersion", VERSION)?;
    set("DisplayIcon", &exe.display().to_string())?;
    set("Publisher", "Lys")?;
    set("InstallLocation", &dir)?;
    set("UninstallString", &uninstaller)?;
    set("QuietUninstallString", &format!("{uninstaller} --quiet"))?;
    set("URLInfoAbout", HOME)?;
    for (name, value) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", (files::size(&place.dir) >> 10) as u32)] {
        let data = Some(&value as *const u32 as _);
        unsafe { RegSetKeyValueW(root, &HSTRING::from(ENTRY), &HSTRING::from(name), REG_DWORD.0, data, 4) }.ok()?;
    }
    Ok(())
}
fn remove_from_windows(place: &Place) {
    let root = place.keys.0;
    let tree = |key: &str| unsafe {
        let _ = RegDeleteTreeW(root, &HSTRING::from(key));
    };
    let value = |key: &str, name: &str| unsafe {
        let _ = RegDeleteKeyValueW(root, &HSTRING::from(key), &HSTRING::from(name));
    };
    tree(&format!("Software\\Classes\\{KIND}"));
    tree(&format!("Software\\Classes\\AppUserModelId\\{ID}"));
    tree(CLIENT);
    tree(ENTRY);
    value("Software\\RegisteredApplications", "Lys");
    for file in FILES {
        value(&format!("Software\\Classes\\{file}\\OpenWithProgids"), KIND);
    }
    if place.is_real() {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        Storage::FileSystem::GetLongPathNameW,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
    };

    /// The full name of a folder. Shortcuts keep it even when they are given a short one, such as RUNNER~1.
    fn long(path: &Path) -> PathBuf {
        let mut name = [0u16; 1024];
        let size = unsafe { GetLongPathNameW(&HSTRING::from(path.as_os_str()), Some(&mut name)) } as usize;
        assert!(size > 0 && size < name.len(), "{}", path.display());
        OsString::from_wide(&name[..size]).into()
    }

    /// Nothing here touches the menus or the registry of the user.
    #[test]
    fn adds_then_removes_everything() {
        let root = std::env::temp_dir().join(format!("lys-setup-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = long(&root);
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let place = Place::for_tests(&root).unwrap();
        fs::create_dir_all(&place.dir).unwrap();
        fs::create_dir_all(place.data.join("engine")).unwrap();
        fs::write(place.browser(), "x".repeat(4096)).unwrap();

        // What a copy of Lys that was not installed had left, and the shortcut of another program.
        let (old, icon) = (root.join("old\\Lys.exe"), root.join("site.ico"));
        place::write_link(&place.pins.join("Lys.lnk"), &old, "", &old, ID).unwrap();
        place::write_link(&place.programs.join("Site.lnk"), &old, "--app=https://a.fr", &icon, "Lys.Site.1").unwrap();
        place::write_link(&place.programs.join("Other.lnk"), &old, "", &old, "Other").unwrap();

        assert!(finish(&place, &[Step::Links, Step::Windows], true, &|_| {}).is_empty());
        for file in [
            place.pins.join("Lys.lnk"),
            place.programs.join("Site.lnk"),
            place.programs.join("Lys.lnk"),
            place.desktop.join("Lys.lnk"),
        ] {
            assert_eq!(open_link(&file).unwrap().1, place.browser(), "{}", file.display());
        }
        assert_eq!(open_link(&place.programs.join("Other.lnk")).unwrap().1, old);
        assert_eq!(place.installed().as_deref(), Some(VERSION));
        let abilities = read(place.keys.0, "Software\\RegisteredApplications", "Lys").unwrap();
        assert_eq!(read(place.keys.0, &format!("{abilities}\\URLAssociations"), "https").as_deref(), Some(KIND));

        // An update does not bring back a shortcut that the user has deleted.
        fs::remove_file(place.desktop.join("Lys.lnk")).unwrap();
        assert!(finish(&place, &[Step::Links], false, &|_| {}).is_empty());
        assert!(links(&place.desktop).is_empty());

        assert!(matches!(uninstall(&place, false, &|_| {}), End::Done));
        assert!(!place.dir.exists() && place.data.exists());
        assert_eq!(links(&place.programs), [place.programs.join("Other.lnk")]);
        assert!(read(place.keys.0, ENTRY, "DisplayVersion").is_none());
        assert!(read(place.keys.0, "Software\\RegisteredApplications", "Lys").is_none());
        assert!(read(place.keys.0, &format!("Software\\Classes\\{KIND}\\shell\\open\\command"), "").is_none());
        assert!(matches!(uninstall(&place, true, &|_| {}), End::Done));
        assert!(!place.data.exists());
        let _ = unsafe { RegCloseKey(place.keys.0) };
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn compares_versions() {
        assert!(number("0.10.0") > number("0.9.9") && number("1.0.0") == number("1.0.0"));
    }
}
