//! The update's cryptography, all through Windows CNG: SHA-256, HMAC-SHA256 and ECDSA P-256
//! verification. No key material is ever logged.

use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS,
    BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_KEY_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALG_HANDLE, BCryptHash,
    BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
};
use windows::core::{Owned, PCWSTR};

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    // SAFETY: both buffers are live slices passed with their own lengths.
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    // The pseudo-handle hash can't fail for in-memory input; a failure would be a broken Windows.
    assert!(st.is_ok(), "BCryptHash(SHA-256) failed: {:#010x}", st.0);
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    // SAFETY: as in `sha256`; the key is only read.
    let st = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), data, &mut out) };
    assert!(st.is_ok(), "BCryptHash(HMAC-SHA256) failed: {:#010x}", st.0);
    out
}

/// Equal in time independent of where they differ (lengths are not secret).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lower- or upper-case hex of exactly `N` bytes.
pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.as_bytes();
    if s.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(std::str::from_utf8(&s[2 * i..2 * i + 2]).ok()?, 16).ok()?;
    }
    Some(out)
}

/// True only when `sig` (IEEE P1363 r‖s, 64 bytes) is a valid ECDSA P-256 signature of the
/// SHA-256 of `data` by `public` (uncompressed X‖Y).
pub fn verify_p256(public: &[u8; 64], data: &[u8], sig: &[u8]) -> bool {
    if sig.len() != 64 {
        return false;
    }
    // BCRYPT_ECCKEY_BLOB { dwMagic, cbKey } and then X, Y.
    let mut blob = Vec::with_capacity(72);
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(public);
    let hash = sha256(data);
    // SAFETY: every buffer is a live slice passed with its own length; the algorithm and key
    // handles are only used while their `Owned` wrappers (closed on drop, key first) live.
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        let st = BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0));
        if st.is_err() {
            log::warn!("update signature: BCryptOpenAlgorithmProvider failed: {:#010x}", st.0);
            return false;
        }
        let alg = Owned::new(alg);
        let mut key = BCRYPT_KEY_HANDLE::default();
        let st = BCryptImportKeyPair(*alg, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0);
        if st.is_err() {
            log::warn!("update signature: BCryptImportKeyPair failed: {:#010x}", st.0);
            return false;
        }
        let key = Owned::new(key);
        BCryptVerifySignature(*key, None, &hash, sig, BCRYPT_FLAGS(0)).is_ok()
    }
}

/// A throwaway P-256 key made in memory for tests: never written anywhere.
#[cfg(test)]
pub struct TestKey(Owned<BCRYPT_KEY_HANDLE>, #[allow(dead_code)] Owned<BCRYPT_ALG_HANDLE>);

#[cfg(test)]
impl TestKey {
    pub fn new() -> Self {
        use windows::Win32::Security::Cryptography::{BCryptFinalizeKeyPair, BCryptGenerateKeyPair};
        // SAFETY: handles are wrapped in `Owned` as soon as they exist.
        unsafe {
            let mut alg = BCRYPT_ALG_HANDLE::default();
            BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)).ok().unwrap();
            let alg = Owned::new(alg);
            let mut key = BCRYPT_KEY_HANDLE::default();
            BCryptGenerateKeyPair(*alg, &mut key, 256, 0).ok().unwrap();
            let key = Owned::new(key);
            BCryptFinalizeKeyPair(*key, 0).ok().unwrap();
            TestKey(key, alg)
        }
    }

    pub fn public(&self) -> [u8; 64] {
        use windows::Win32::Security::Cryptography::BCryptExportKey;
        let mut buf = [0u8; 72];
        let mut len = 0u32;
        // SAFETY: the buffer is large enough for a P-256 public blob (8 + 64 bytes).
        unsafe { BCryptExportKey(*self.0, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut buf), &mut len, 0).ok().unwrap() };
        assert_eq!(len, 72);
        buf[8..].try_into().unwrap()
    }

    pub fn sign(&self, data: &[u8]) -> [u8; 64] {
        use windows::Win32::Security::Cryptography::BCryptSignHash;
        let hash = sha256(data);
        let mut sig = [0u8; 64];
        let mut len = 0u32;
        // SAFETY: as above; P1363 r‖s is 64 bytes for P-256.
        unsafe { BCryptSignHash(*self.0, None, &hash, Some(&mut sig), &mut len, BCRYPT_FLAGS(0)).ok().unwrap() };
        assert_eq!(len, 64);
        sig
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // RFC 4231 test case 2.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(ct_eq(b"abc", b"abc") && !ct_eq(b"abc", b"abd") && !ct_eq(b"abc", b"ab"));
        assert_eq!(unhex::<2>("0aFf"), Some([0x0a, 0xff]));
        assert_eq!(unhex::<2>("0aF"), None);
        assert_eq!(unhex::<1>("zz"), None);
    }

    #[test]
    fn a_throwaway_key_signs_what_verify_accepts() {
        let k = TestKey::new();
        let sig = k.sign(b"data");
        assert!(verify_p256(&k.public(), b"data", &sig), "positive control");
        assert!(!verify_p256(&k.public(), b"datb", &sig));
        assert!(!verify_p256(&TestKey::new().public(), b"data", &sig));
        assert!(!verify_p256(&k.public(), b"data", &sig[..63]));
    }
}
