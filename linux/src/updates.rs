//! New versions of an installed Lys. Once a day, a signed note on GitHub gives the last version and the hashes of its
//! packages. The one of this system waits until the user asks for it. Only the administrator can install a package, so
//! the desktop asks for a password, then a second Lys checks everything again before it installs.
use crate::{crypto, extensions::number, http, place};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const RELEASES: &str = "https://github.com/Lys-Browser/lys/releases/latest/download";
/// Only the publisher of Lys has the private half.
const KEY: &[u8] = include_bytes!("../../assets/update-key.der");
/// Another file than the one of Windows, whose note only knows one installer.
const NOTE: &str = "update-linux.json";
const PACKAGE: &str = "package";
/// Where the packages put Lys.
const PROGRAM: &str = "/usr/lib/lys/lys";
/// Asks for the password of an administrator. The package of Lys has a file that says why, in the dialog.
const ASK: &str = "/usr/bin/pkexec";
const AS_ROOT: &str = "--install-update";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Without an answer, the next try waits this long.
const RETRY: Duration = Duration::from_secs(3600);

static BUSY: AtomicBool = AtomicBool::new(false);
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
pub enum Found {
    Latest,
    /// This version is downloaded and checked.
    Ready(String),
}

fn releases() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("LYS_TEST_UPDATES") {
        return url;
    }
    RELEASES.into()
}
/// Other users can write in the temporary folder of the system, so the package waits among the files of Lys.
fn folder() -> PathBuf {
    place::data_folder().join("update")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum System {
    Debian,
    Fedora,
    Arch,
}
impl System {
    /// Its name in the note.
    fn name(self) -> &'static str {
        match self {
            System::Debian => "deb",
            System::Fedora => "rpm",
            System::Arch => "arch",
        }
    }
    /// The names that `package/build.sh` gives.
    fn file(self, version: &str) -> String {
        match self {
            System::Debian => format!("Lys_{version}_amd64.deb"),
            System::Fedora => format!("Lys-{version}.x86_64.rpm"),
            System::Arch => format!("lys-{version}-1-x86_64.pkg.tar.zst"),
        }
    }
    /// The command that installs a package and what it needs, without a question.
    fn install(self, file: &Path) -> Command {
        let has = |name: &str| Path::new("/usr/bin").join(name).is_file();
        let (name, arguments): (_, &[&str]) = match self {
            System::Debian => ("apt-get", &["-y", "-q", "-o", "DPkg::Lock::Timeout=120", "install"]),
            System::Arch => ("pacman", &["-U", "--noconfirm"]),
            // Lys checked the signature, which is its own and not one that these know.
            System::Fedora if has("dnf") => ("dnf", &["-y", "--nogpgcheck", "install"]),
            System::Fedora if has("zypper") => {
                ("zypper", &["--non-interactive", "--no-gpg-checks", "install", "--allow-unsigned-rpm"])
            }
            System::Fedora => ("rpm", &["-U"]),
        };
        let mut c = Command::new(name);
        c.args(arguments).arg(file).env("DEBIAN_FRONTEND", "noninteractive");
        c
    }
}
/// The system whose package put this Lys in place, if there is one.
fn system() -> Option<System> {
    static SYSTEM: OnceLock<Option<System>> = OnceLock::new();
    *SYSTEM.get_or_init(|| {
        if place::program() != Path::new(PROGRAM) {
            return None;
        }
        if Path::new("/var/lib/dpkg/info/lys.list").is_file() {
            return Some(System::Debian);
        }
        let mut arch = fs::read_dir("/var/lib/pacman/local").into_iter().flatten().flatten();
        if arch.any(|e| is_arch_entry(&e.file_name().to_string_lossy())) {
            return Some(System::Arch);
        }
        // Some systems of this family are read-only, and change as a whole.
        let asked = || Command::new("rpm").args(["-q", "lys"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        let fedora = !Path::new("/run/ostree-booted").exists() && asked().is_ok_and(|s| s.success());
        fedora.then_some(System::Fedora)
    })
}
/// Folders of installed packages, such as `lys-0.6.0-1`.
fn is_arch_entry(name: &str) -> bool {
    name.strip_prefix("lys-").is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
}
/// Whether Lys can replace itself: it came from a package, and the desktop can ask for a password.
pub fn installed() -> bool {
    system().is_some() && Path::new(ASK).is_file()
}

struct Note {
    version: String,
    sha256: Vec<u8>,
}
/// Returns the note only if the publisher signed it for this system. The version is signed too, so that an old package
/// cannot pass for a new one.
fn read_note(text: &str, system: System, key: &[u8]) -> Option<Note> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let (version, name) = (v["version"].as_str()?, system.name());
    let hash = v[name]["sha256"].as_str()?;
    let signature = BASE64_STANDARD.decode(v[name]["signature"].as_str()?).ok()?;
    let signed = format!("Lys {version} {name} {hash}");
    if !crypto::is_signed(key, &crypto::sha256(&[signed.as_bytes()]), &signature) {
        return None;
    }
    let sha256: Option<Vec<u8>> =
        (0..hash.len()).step_by(2).map(|i| u8::from_str_radix(hash.get(i..i + 2)?, 16).ok()).collect();
    Some(Note { version: version.into(), sha256: sha256.filter(|h| h.len() == 32)? })
}
fn is_newer(version: &str) -> bool {
    number(version) > number(VERSION)
}

/// The package that waits with its note, checked again, as the folder can be written by any program of the user.
fn read_waiting() -> Option<(Note, String, Vec<u8>)> {
    let text = fs::read_to_string(folder().join(NOTE)).ok()?;
    let note = read_note(&text, system()?, KEY)?;
    if !is_newer(&note.version) {
        // Installed since.
        forget();
        return None;
    }
    let package = fs::read(folder().join(PACKAGE)).ok()?;
    (crypto::sha256(&[&package]) == note.sha256).then_some((note, text, package))
}
/// Version of the package that waits.
pub fn waiting() -> Option<String> {
    read_waiting().map(|w| w.0.version)
}
fn forget() {
    let _ = fs::remove_file(folder().join(PACKAGE));
    let _ = fs::remove_file(folder().join(NOTE));
}

/// Whether the daily check is due. After a failure, it waits an hour.
pub fn is_due() -> bool {
    let mark = fs::metadata(folder().join("checked")).and_then(|m| m.modified()).ok();
    let checked = mark.and_then(|t| t.elapsed().ok()).is_some_and(|a| a < Duration::from_secs(86400));
    let tried = TRIED.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed() < RETRY);
    !checked && !tried && !BUSY.load(Ordering::Relaxed)
}
/// Asks GitHub, then downloads the package of a newer version. `Err` when something did not answer as it should.
/// Only one check runs at a time: the others get `Err`.
pub fn check() -> Result<Found, ()> {
    if BUSY.swap(true, Ordering::Relaxed) {
        return Err(());
    }
    if let Ok(mut t) = TRIED.lock() {
        *t = Some(Instant::now());
    }
    let found = look();
    BUSY.store(false, Ordering::Relaxed);
    if found.is_ok() {
        let _ = fs::create_dir_all(folder()).and_then(|_| fs::write(folder().join("checked"), b""));
    }
    found
}
fn look() -> Result<Found, ()> {
    let system = system().ok_or(())?;
    let text = get(&format!("{}/{NOTE}", releases()))?;
    let text = String::from_utf8(text).map_err(|_| ())?;
    let note = read_note(&text, system, KEY).ok_or(())?;
    if !is_newer(&note.version) {
        forget();
        return Ok(Found::Latest);
    }
    if waiting().as_deref() == Some(note.version.as_str()) {
        return Ok(Found::Ready(note.version));
    }
    let package = get(&format!("{}/{}", releases(), system.file(&note.version)))?;
    if crypto::sha256(&[&package]) != note.sha256 {
        return Err(());
    }
    let (dir, part) = (folder(), folder().join(format!("{PACKAGE}.part")));
    let written = fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&part, &package))
        .and_then(|_| fs::rename(&part, dir.join(PACKAGE)))
        .and_then(|_| fs::write(dir.join(NOTE), text));
    written.map(|_| Found::Ready(note.version)).map_err(|_| ())
}
/// Downloads a file, without cookies. GitHub sends its files from another address.
pub fn get(url: &str) -> Result<Vec<u8>, ()> {
    http::get(url).map(|a| a.body).ok_or(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Installed {
    Done,
    /// The user closed the dialog of the password.
    Refused,
    Failed,
}
/// Asks for the password, then installs the package that waits. It takes a while, so never on the thread of the windows.
pub fn install() -> Installed {
    let Some((_, note, package)) = read_waiting() else { return Installed::Failed };
    // On a single line.
    let note = note.replace(['\r', '\n'], " ");
    // pkexec refuses a shell that the system does not list.
    // The other Lys gets the package through a pipe: the administrator cannot always read the files of the user.
    let started = Command::new(ASK)
        .args([PROGRAM, AS_ROOT])
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn();
    let Ok(mut child) = started else { return Installed::Failed };
    if let Some(mut pipe) = child.stdin.take() {
        // It breaks when the user refuses. The exit code tells.
        let _ = pipe.write_all(format!("{note}\n").as_bytes()).and_then(|_| pipe.write_all(&package));
    }
    match child.wait().ok().and_then(|s| s.code()) {
        Some(0) => Installed::Done,
        Some(126) => Installed::Refused,
        _ => Installed::Failed,
    }
}

/// The part that runs as administrator, with the note then the package on its input. It trusts nothing but the
/// signature. Gives the exit code if this process is there for that.
pub fn run_as_root() -> Option<i32> {
    if std::env::args_os().nth(1)? != AS_ROOT {
        return None;
    }
    let r = install_from(io::stdin().lock());
    if let Err(e) = &r {
        eprintln!("Lys could not be updated: {e}");
    }
    Some(r.is_err().into())
}
fn install_from(input: impl BufRead) -> io::Result<()> {
    const LONGEST_NOTE: u64 = 16 << 10;
    const LARGEST: u64 = 512 << 20;
    let system = system().ok_or_else(|| io::Error::other("this Lys did not come from a package"))?;
    let mut line = vec![];
    let mut input = input.take(LONGEST_NOTE);
    input.read_until(b'\n', &mut line)?;
    let text = String::from_utf8(line).map_err(io::Error::other)?;
    let note = read_note(&text, system, KEY).ok_or_else(|| io::Error::other("the note is not signed"))?;
    // The user may have installed it by hand while Lys was open.
    if note.version == VERSION {
        return Ok(());
    }
    if !is_newer(&note.version) {
        return Err(io::Error::other("this version is older"));
    }
    input.set_limit(LARGEST);
    let mut package = vec![];
    input.read_to_end(&mut package)?;
    if crypto::sha256(&[&package]) != note.sha256 {
        return Err(io::Error::other("the package is not the one of the note"));
    }
    // Nobody else can open this folder, so what is installed is what was checked.
    let name: String = crypto::random::<16>().ok_or(io::ErrorKind::Other)?.iter().map(|b| format!("{b:02x}")).collect();
    let dir = Path::new("/var/tmp").join(format!("lys-{name}"));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let file = dir.join(system.file(&note.version));
    let done = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(&package))
        .and_then(|_| system.install(&file).stdin(Stdio::null()).status());
    let _ = fs::remove_dir_all(&dir);
    if done?.success() { Ok(()) } else { Err(io::Error::other("the package manager refused it")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::{Pkcs1v15Sign, RsaPrivateKey, pkcs8::EncodePublicKey, rand_core::OsRng};
    use serde_json::json;

    #[test]
    fn reads_only_signed_notes() {
        let private = RsaPrivateKey::new(&mut OsRng, 1024).unwrap();
        let key = private.to_public_key().to_public_key_der().unwrap();
        let hash = "0a".repeat(32);
        let sign = |text: &str| {
            let text = crypto::sha256(&[text.as_bytes()]);
            BASE64_STANDARD.encode(private.sign(Pkcs1v15Sign::new::<sha2::Sha256>(), &text).unwrap())
        };
        let part = |name| json!({ "sha256": hash, "signature": sign(&format!("Lys 9.0.0 {name} {hash}")) });
        let good = json!({ "version": "9.0.0", "deb": part("deb"), "rpm": part("rpm") }).to_string();
        let read = |text: &str, system| read_note(text, system, key.as_bytes());

        let note = read(&good, System::Debian).unwrap();
        assert_eq!((note.version.as_str(), note.sha256), ("9.0.0", vec![10; 32]));
        assert!(read(&good, System::Fedora).is_some());
        // Nothing for this system, another version, another package, or the package of another system.
        assert!(read(&good, System::Arch).is_none());
        assert!(read(&good.replace("9.0.0", "9.0.1"), System::Debian).is_none());
        assert!(read(&good.replace("0a0a", "0b0a"), System::Debian).is_none());
        let mixed = json!({ "version": "9.0.0", "deb": part("rpm") }).to_string();
        assert!(read(&mixed, System::Debian).is_none());
        // The note of Windows, and a note that the publisher did not sign.
        let windows = json!({ "sha256": hash, "signature": sign(&format!("Lys 9.0.0 {hash}")) });
        assert!(read(&json!({ "version": "9.0.0", "deb": windows }).to_string(), System::Debian).is_none());
        assert!(read_note(&good, System::Debian, KEY).is_none());
    }
    #[test]
    fn knows_what_is_newer() {
        assert!(is_newer("0.10.0") && !is_newer(VERSION) && !is_newer("0.1.9"));
    }
    /// The names come from the script that makes the packages.
    #[test]
    fn knows_the_packages() {
        let script = include_str!("../package/build.sh");
        for (system, version) in
            [(System::Debian, "${version}"), (System::Fedora, "$version"), (System::Arch, "$version")]
        {
            assert!(script.contains(&system.file(version)), "{system:?}");
        }
        assert!(is_arch_entry("lys-0.6.0-1") && !is_arch_entry("lys-themes-1.0-1") && !is_arch_entry("lysa-1-1"));
    }
}
