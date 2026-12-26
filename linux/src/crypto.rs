//! Encryption and signatures.
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use hmac::{Hmac, Mac};
use rsa::{Pkcs1v15Sign, RsaPublicKey, pkcs8::DecodePublicKey};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, sync::OnceLock};

/// Encrypts or decrypts with a key that only the user of this computer can read.
pub fn protect(bytes: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    let key = own_key()?;
    if encrypt { seal(&key, b"lys", bytes) } else { open(&key, b"lys", bytes) }
}
/// Made once, in a file that other users cannot open. It stays apart from the profiles, so that a copy of one of
/// them does not hold it.
fn own_key() -> Option<[u8; 32]> {
    static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();
    *KEY.get_or_init(|| {
        let path = crate::place::data_folder().join("key");
        let read = || fs::read(&path).ok()?.try_into().ok();
        if let Some(k) = read() {
            return Some(k);
        }
        let _ = fs::create_dir_all(path.parent()?);
        let new = random::<32>()?;
        // Another Lys can make it at the same time. Then its key is the one to use.
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).ok();
        match file.as_mut().map(|f| f.write_all(&new)) {
            Some(Ok(())) => Some(new),
            _ => read(),
        }
    })
}

/// Hash of all the parts together.
pub fn sha256(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha256::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().to_vec()
}

/// Checks an RSA signature (PKCS #1, SHA-256). The key is in the usual DER form.
pub fn is_signed(key: &[u8], hash: &[u8], signature: &[u8]) -> bool {
    RsaPublicKey::from_public_key_der(key)
        .is_ok_and(|k| k.verify(Pkcs1v15Sign::new::<Sha256>(), hash, signature).is_ok())
}

/// Random bytes, or nothing if the system fails: no key may be made without them.
pub fn random<const N: usize>() -> Option<[u8; N]> {
    let mut v = [0; N];
    getrandom::fill(&mut v).ok().map(|_| v)
}

/// HMAC-SHA-256 of all the parts together.
pub fn hmac(key: &[u8], parts: &[&[u8]]) -> Option<[u8; 32]> {
    let mut h = <Hmac<Sha256> as Mac>::new_from_slice(key).ok()?;
    parts.iter().for_each(|p| h.update(p));
    Some(h.finalize().into_bytes().into())
}

const NONCE: usize = 12;
/// Encrypts with AES-256-GCM. `name` says what the data is, so that it cannot be taken for something else.
pub fn seal(key: &[u8; 32], name: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let nonce = random::<NONCE>()?;
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    let out = c.encrypt(Nonce::from_slice(&nonce), Payload { msg: data, aad: name }).ok()?;
    Some([&nonce[..], &out].concat())
}
/// Opens what `seal` has made with the same key and name.
pub fn open(key: &[u8; 32], name: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let (nonce, data) = data.split_at_checked(NONCE)?;
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    c.decrypt(Nonce::from_slice(nonce), Payload { msg: data, aad: name }).ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hashes() {
        let hex: String = sha256(&[b"a", b"bc"]).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
    #[test]
    fn seals() {
        let key = random::<32>().unwrap();
        let sealed = seal(&key, b"a", b"secret").unwrap();
        assert_eq!(open(&key, b"a", &sealed).unwrap(), b"secret");
        assert_ne!(sealed, seal(&key, b"a", b"secret").unwrap());
        assert_eq!(open(&key, b"b", &sealed), None);
        assert_eq!(open(&[0; 32], b"a", &sealed), None);
        for n in 0..sealed.len() {
            assert_eq!(open(&key, b"a", &sealed[..n]), None);
        }
    }
    #[test]
    fn signs_with_a_key() {
        // Second case of RFC 4231.
        let v = hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"]).unwrap();
        let hex: String = v.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }
}
