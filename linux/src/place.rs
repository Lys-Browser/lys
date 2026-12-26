//! What Lys writes for the desktop: the entries that open it from the list of apps.
use crate::i18n::t;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Name of the entry of Lys, which the desktop also groups its windows under.
pub const ID: &str = "lys";
/// Kinds of files and links that Lys opens.
const KINDS: &str = "text/html;application/xhtml+xml;application/pdf;x-scheme-handler/http;x-scheme-handler/https;";

fn folder(variable: &str, usual: &str) -> PathBuf {
    let set = std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    set.unwrap_or_else(|| home().join(usual))
}
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}
pub fn config_folder() -> PathBuf {
    folder("XDG_CONFIG_HOME", ".config")
}
pub fn data_home() -> PathBuf {
    folder("XDG_DATA_HOME", ".local/share")
}
/// Where Lys keeps everything.
pub fn data_folder() -> PathBuf {
    std::env::var_os("LYS_DATA").map_or_else(|| data_home().join(ID), Into::into)
}
/// The program of Lys, even when a new version took its place since this one started.
pub fn program() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned();
    exe.strip_suffix(" (deleted)").map(PathBuf::from).unwrap_or_else(|| exe.clone().into())
}
/// Where the desktop looks for the apps of the user.
pub fn programs() -> PathBuf {
    std::env::var_os("LYS_TEST_PROGRAMS").map_or_else(|| data_home().join("applications"), Into::into)
}

/// Writes an argument the way `Exec` lines want it.
pub fn quote(argument: &str) -> String {
    let mut s = String::from("\"");
    for c in argument.chars().filter(|c| !c.is_control()) {
        match c {
            // The line is read twice, first as a text, then as a command.
            '"' | '`' | '$' => s.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
            '\\' => s.push_str("\\\\\\\\"),
            '%' => s.push_str("%%"),
            c => s.push(c),
        }
    }
    s + "\""
}
/// One line of an entry.
fn line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().replace('\\', "\\\\")
}
pub struct Entry<'a> {
    pub name: &'a str,
    pub arguments: &'a [String],
    pub icon: &'a Path,
    pub class: &'a str,
    /// Name and arguments of what its menu offers.
    pub more: Vec<(String, Vec<String>)>,
    pub is_browser: bool,
}
pub fn write_entry(file: &Path, exe: &Path, e: &Entry) -> std::io::Result<()> {
    let start = |v: &[String]| -> String {
        std::iter::once(quote(&exe.to_string_lossy())).chain(v.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ")
    };
    let mut s = format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={}{}\nIcon={}\nStartupWMClass={}\nStartupNotify=true\n",
        line(e.name),
        start(e.arguments),
        // What follows the dashes is never read as an option.
        if e.is_browser { " -- %U" } else { "" },
        line(&e.icon.to_string_lossy()),
        e.class,
    );
    if e.is_browser {
        s += &format!("GenericName={}\nCategories=Network;WebBrowser;\nMimeType={KINDS}\n", line(&t("about_text")));
    }
    if !e.more.is_empty() {
        s += &format!("Actions={}\n", (0..e.more.len()).map(|i| format!("a{i};")).collect::<String>());
        for (i, (name, arguments)) in e.more.iter().enumerate() {
            s += &format!("\n[Desktop Action a{i}]\nName={}\nExec={}\n", line(name), start(arguments));
        }
    }
    fs::create_dir_all(file.parent().unwrap_or(file))?;
    fs::write(file, s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_entries() {
        let file = std::env::temp_dir().join(format!("lys-entry-{}/a.desktop", std::process::id()));
        let more = vec![("New\nwindow".to_string(), vec!["--new-window".to_string()])];
        let e = Entry { name: "Lys", arguments: &[], icon: Path::new("lys"), class: ID, more, is_browser: true };
        write_entry(&file, Path::new("/opt/my lys/lys"), &e).unwrap();
        let s = fs::read_to_string(&file).unwrap();
        assert!(s.contains("Exec=\"/opt/my lys/lys\" -- %U\n") && s.contains("Actions=a0;\n"), "{s}");
        assert!(s.contains("[Desktop Action a0]\nName=New window\nExec=\"/opt/my lys/lys\" \"--new-window\"\n"));
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
        assert_eq!(quote("https://a.fr/%20$x"), "\"https://a.fr/%%20\\\\$x\"");
    }
}
