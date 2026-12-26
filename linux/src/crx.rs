//! Extension packages of the Chrome Web Store: a signed header followed by a zip archive.
use crate::crypto;
use std::{fs, io, path::Path};

/// More than any real extension, so that a broken package cannot fill the disk.
const MAX_FILES: usize = 20_000;
const MAX_SIZE: usize = 600 << 20;

/// Extracts the package of extension `id` into the empty folder `to`. Returns its public key, which goes with the id.
/// Fails unless the package is signed with the key of that extension.
pub fn extract(package: &[u8], id: &str, to: &Path) -> Option<Vec<u8>> {
    let (key, archive) = verify(package, id)?;
    unzip(archive, to)?;
    Some(key)
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// The id of an extension is the start of the hash of its key, written with the letters `a` to `p`.
pub fn id_of(key: &[u8]) -> String {
    let hash = crypto::sha256(&[key]);
    hash.iter().take(16).flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// Checks the signature made with the key of this extension. Returns the key and the archive.
fn verify<'a>(b: &'a [u8], id: &str) -> Option<(Vec<u8>, &'a [u8])> {
    const RSA_PROOF: u64 = 2;
    const SIGNED_DATA: u64 = 10_000;
    if b.get(..4)? != b"Cr24" || u32_at(b, 4)? != 3 {
        return None;
    }
    let end = 12usize.checked_add(u32_at(b, 8)?)?;
    let (header, archive) = (fields(b.get(12..end)?)?, b.get(end..)?);
    let signed = header.iter().find(|f| f.0 == SIGNED_DATA)?.1;
    let size = (signed.len() as u32).to_le_bytes();
    for (_, proof) in header.iter().filter(|f| f.0 == RSA_PROOF) {
        let proof = fields(proof)?;
        let part = |n| proof.iter().find(|f| f.0 == n).map(|f| f.1);
        let (key, signature) = (part(1)?, part(2)?);
        if id_of(key) == id {
            let hash = crypto::sha256(&[b"CRX3 SignedData\0", &size, signed, archive]);
            return crypto::is_signed(key, &hash, signature).then(|| (key.to_vec(), archive));
        }
    }
    None
}
/// Fields of a protocol buffer, which only holds byte strings here.
fn fields(mut b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn number(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..63).step_by(7) {
            let (x, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(x & 127) << shift;
            if x & 128 == 0 {
                return Some(n);
            }
        }
        None
    }
    let mut v = vec![];
    while !b.is_empty() {
        let key = number(&mut b)?;
        let size = number(&mut b)? as usize;
        if key & 7 != 2 || size > b.len() {
            return None;
        }
        let (x, rest) = b.split_at(size);
        v.push((key >> 3, x));
        b = rest;
    }
    Some(v)
}

fn unzip(b: &[u8], to: &Path) -> Option<()> {
    const END: usize = 0x0605_4b50;
    const ENTRY: usize = 0x0201_4b50;
    const LOCAL: usize = 0x0403_4b50;
    // The index is at the end, before an optional comment.
    let end = (0..=b.len().checked_sub(22)?).rev().take(66_000).find(|i| u32_at(b, *i) == Some(END))?;
    let (count, mut at) = (u16_at(b, end + 10)?, u32_at(b, end + 16)?);
    if count > MAX_FILES {
        return None;
    }
    let mut left = MAX_SIZE;
    for _ in 0..count {
        if u32_at(b, at)? != ENTRY {
            return None;
        }
        let (method, packed, size) = (u16_at(b, at + 10)?, u32_at(b, at + 20)?, u32_at(b, at + 24)?);
        let (name, extra, comment) = (u16_at(b, at + 28)?, u16_at(b, at + 30)?, u16_at(b, at + 32)?);
        let start = u32_at(b, at + 42)?;
        let path = std::str::from_utf8(b.get(at + 46..at + 46 + name)?).ok()?;
        at += 46 + name + extra + comment;
        // Never writes outside of the folder.
        let safe = |p: &str| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':', '\0']);
        if !path.trim_end_matches('/').split('/').all(safe) {
            return None;
        }
        // Signatures of the store, which the engine refuses in a folder.
        if path.starts_with("_metadata/") {
            continue;
        }
        let file = to.join(path);
        if path.ends_with('/') {
            fs::create_dir_all(file).ok()?;
            continue;
        }
        if u32_at(b, start)? != LOCAL || size > left {
            return None;
        }
        left -= size;
        let data = start + 30 + u16_at(b, start + 26)? + u16_at(b, start + 28)?;
        let data = b.get(data..data.checked_add(packed)?)?;
        let content = match method {
            0 => data.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()?,
            _ => return None,
        };
        if content.len() != size {
            return None;
        }
        write(&file, &content).ok()?;
    }
    Some(())
}
fn write(file: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(d) = file.parent() {
        fs::create_dir_all(d)?;
    }
    fs::write(file, content)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn zip(name: &str) -> Vec<u8> {
        let le = |n: u32, size: usize| n.to_le_bytes()[..size].to_vec();
        let data = b"hello";
        let mut v = [le(0x0403_4b50, 4), vec![0; 14], le(5, 4), le(5, 4), le(name.len() as u32, 2), le(0, 2)].concat();
        v.extend(name.as_bytes());
        v.extend(data);
        let at = v.len() as u32;
        v.extend([le(0x0201_4b50, 4), vec![0; 16], le(5, 4), le(5, 4), le(name.len() as u32, 2), vec![0; 16]].concat());
        v.extend(name.as_bytes());
        let size = v.len() as u32 - at;
        v.extend([le(0x0605_4b50, 4), vec![0; 4], le(1, 2), le(1, 2), le(size, 4), le(at, 4), le(0, 2)].concat());
        v
    }
    #[test]
    fn unzips_inside_the_folder_only() {
        let d = std::env::temp_dir().join(format!("lys-zip-{}", std::process::id()));
        assert_eq!(unzip(&zip("a/b.txt"), &d), Some(()));
        assert_eq!(fs::read(d.join("a/b.txt")).unwrap(), b"hello");
        for bad in ["../x", "a/../../x", "C:/x", "a\\x", "/x"] {
            assert_eq!(unzip(&zip(bad), &d), None, "{bad}");
        }
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn refuses_unsigned_packages() {
        assert!(verify(b"Cr24\x03\0\0\0\0\0\0\0", "a").is_none());
        assert!(verify(b"PK", "a").is_none());
    }
}
