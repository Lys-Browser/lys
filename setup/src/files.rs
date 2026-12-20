//! Puts the files of Lys in their folder: all of them, or none.
//!
//! The new files are first written beside the old ones. They then take their names, and the old ones stay aside until
//! everything is in place.
use crate::install::Failure;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::Storage::FileSystem::{MOVEFILE_COPY_ALLOWED, MoveFileExW, REPLACE_FILE_FLAGS, ReplaceFileW},
    core::HSTRING,
};

pub const BROWSER: &str = "Lys.exe";
pub const UNINSTALLER: &str = "uninstall.exe";
/// The browser comes last: it is the one that must never be missing.
const NAMES: [&str; 2] = [UNINSTALLER, BROWSER];

/// The browser, compressed by `build.rs` after its size.
static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/browser"));

pub enum Stop {
    Asked,
    Failed(Failure),
}
impl Stop {
    fn at(file: &Path) -> impl Fn(io::Error) -> Stop {
        move |e| Stop::Failed(Failure::from_io(&e, file))
    }
}

fn beside(dir: &Path, name: &str, end: &str) -> PathBuf {
    dir.join(format!("{name}.{end}"))
}
fn clear(dir: &Path, ends: &[&str]) {
    for name in NAMES {
        for end in ends {
            let _ = fs::remove_file(beside(dir, name, end));
        }
    }
}

/// Writes the new files beside the old ones. `share` gets the part that is done, from 0 to 1.
pub fn unpack(dir: &Path, share: impl FnMut(f32), stop: &AtomicBool) -> Result<(), Stop> {
    let done = fs::create_dir_all(dir).map_err(Stop::at(dir)).and_then(|_| {
        clear(dir, &["new", "old"]);
        // The installer is also what repairs and removes Lys later.
        if let Ok(me) = std::env::current_exe() {
            let copy = beside(dir, UNINSTALLER, "new");
            fs::copy(me, &copy).map_err(Stop::at(&copy))?;
        }
        write_browser(PACKED, &beside(dir, BROWSER, "new"), share, stop)
    });
    if done.is_err() {
        clear(dir, &["new"]);
    }
    done
}
fn write_browser(packed: &[u8], to: &Path, mut share: impl FnMut(f32), stop: &AtomicBool) -> Result<(), Stop> {
    let damaged = || Stop::Failed(Failure::Other("the installer is damaged".into()));
    let (size, mut left) = packed.split_first_chunk::<8>().ok_or_else(damaged)?;
    let size = u64::from_le_bytes(*size);
    if size == 0 {
        return Err(Stop::Failed(Failure::Other("this build of the installer has no browser in it".into())));
    }
    let mut out = File::create(to).map_err(Stop::at(to))?;
    let mut state = InflateState::new_boxed(DataFormat::Zlib);
    let (mut buffer, mut written) = (vec![0; 256 << 10], 0);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Stop::Asked);
        }
        let step = inflate(&mut state, left, &mut buffer, MZFlush::None);
        left = &left[step.bytes_consumed..];
        out.write_all(&buffer[..step.bytes_written]).map_err(Stop::at(to))?;
        written += step.bytes_written as u64;
        share(written as f32 / size as f32);
        match step.status {
            Ok(MZStatus::StreamEnd) => break,
            Ok(_) if step.bytes_consumed + step.bytes_written > 0 => {}
            Err(MZError::Buf) | Err(_) | Ok(_) => return Err(damaged()),
        }
    }
    if written != size {
        return Err(damaged());
    }
    // Without this, a power cut could leave an empty file under the right name.
    out.sync_all().map_err(Stop::at(to))
}

/// Gives the new files their names. If one cannot have it, the old files are back as they were.
pub fn swap(dir: &Path) -> Result<(), Failure> {
    let mut done = vec![];
    for name in NAMES {
        let (to, new, old) = (dir.join(name), beside(dir, name, "new"), beside(dir, name, "old"));
        let had = to.exists();
        let moved = if had { replace(&to, &new, &old) } else { fs::rename(&new, &to) };
        if let Err(e) = moved {
            for (name, had) in done {
                let (to, old): (PathBuf, _) = (dir.join(name), beside(dir, name, "old"));
                if had {
                    let _ = fs::rename(&old, &to);
                } else {
                    let _ = fs::remove_file(&to);
                }
            }
            clear(dir, &["new"]);
            return Err(Failure::from_io(&e, &to));
        }
        done.push((name, had));
    }
    // One that still runs stays until the next install.
    clear(dir, &["old"]);
    Ok(())
}
/// In one step, so that the file is never missing.
fn replace(to: &Path, new: &Path, old: &Path) -> io::Result<()> {
    let name = |p: &Path| HSTRING::from(p.as_os_str());
    unsafe { ReplaceFileW(&name(to), &name(new), &name(old), REPLACE_FILE_FLAGS(0), None, None) }.map_err(from_windows)
}
fn from_windows(e: windows::core::Error) -> io::Error {
    // The code of Windows is in the low half of an HRESULT.
    io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

/// Removes the files of Lys, and their folder if nothing else is in it.
pub fn remove(dir: &Path) -> Result<(), Failure> {
    clear(dir, &["new", "old"]);
    for name in [BROWSER, UNINSTALLER] {
        let file = dir.join(name);
        let runs = || std::env::current_exe().is_ok_and(|me| me == file);
        let gone = if name == UNINSTALLER && runs() { step_aside(&file) } else { fs::remove_file(&file) };
        match gone {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Failure::from_io(&e, &file)),
            _ => {}
        }
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}
/// A program cannot delete itself, but it can move. Windows empties the folder of temporary files.
fn step_aside(file: &Path) -> io::Result<()> {
    let to = std::env::temp_dir().join(format!("lys-uninstall-{}.exe", std::process::id()));
    let (from, to) = (HSTRING::from(file.as_os_str()), HSTRING::from(to.as_os_str()));
    unsafe { MoveFileExW(&from, &to, MOVEFILE_COPY_ALLOWED) }.map_err(from_windows)
}
/// Size of the files of Lys, in bytes.
pub fn size(dir: &Path) -> u64 {
    NAMES.iter().filter_map(|n| fs::metadata(dir.join(n)).ok()).map(|m| m.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("lys-setup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Folder(d)
        }
        fn put(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.0.join(name)).unwrap()
        }
        fn names(&self) -> Vec<String> {
            let name = |e: io::Result<fs::DirEntry>| e.unwrap().file_name().to_string_lossy().into_owned();
            let mut v: Vec<_> = fs::read_dir(&self.0).unwrap().map(name).collect();
            v.sort();
            v
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn pack(bytes: &[u8]) -> Vec<u8> {
        let size = (bytes.len() as u64).to_le_bytes();
        [&size[..], &miniz_oxide::deflate::compress_to_vec_zlib(bytes, 6)].concat()
    }

    #[test]
    fn unpacks_the_browser() {
        let f = Folder::new("unpack");
        let browser: Vec<u8> = (0..900_000u32).flat_map(|i| i.wrapping_mul(i).to_le_bytes()).collect();
        let (to, mut last) = (f.0.join("x"), 0.0);
        let no = AtomicBool::new(false);
        assert!(write_browser(&pack(&browser), &to, |s| last = s, &no).is_ok());
        assert!(fs::read(&to).unwrap() == browser && last == 1.0);
        let mut cut = pack(&browser);
        cut.truncate(cut.len() / 2);
        assert!(matches!(write_browser(&cut, &to, |_| {}, &no), Err(Stop::Failed(Failure::Other(_)))));
        assert!(matches!(write_browser(&pack(&browser), &to, |_| {}, &true.into()), Err(Stop::Asked)));
        assert!(matches!(write_browser(&pack(b""), &to, |_| {}, &no), Err(Stop::Failed(_))));
    }
    #[test]
    fn installs_then_updates() {
        let f = Folder::new("swap");
        f.put("mine.txt", "mine");
        for version in ["1", "2"] {
            f.put("Lys.exe.new", version);
            f.put("uninstall.exe.new", version);
            assert!(swap(&f.0).is_ok());
            assert_eq!((f.read(BROWSER).as_str(), f.read(UNINSTALLER).as_str()), (version, version));
            assert_eq!(f.names(), ["Lys.exe", "mine.txt", "uninstall.exe"]);
        }
        assert_eq!(size(&f.0), 2);
        assert!(remove(&f.0).is_ok());
        assert_eq!(f.names(), ["mine.txt"]);
    }
    #[test]
    fn a_failed_update_changes_nothing() {
        let f = Folder::new("fail");
        f.put(BROWSER, "1");
        f.put(UNINSTALLER, "1");
        // The new browser is missing, after the first file has already changed.
        f.put("uninstall.exe.new", "2");
        assert!(swap(&f.0).is_err());
        assert_eq!((f.read(BROWSER).as_str(), f.read(UNINSTALLER).as_str()), ("1", "1"));
        assert_eq!(f.names(), [BROWSER, UNINSTALLER]);
    }
}
