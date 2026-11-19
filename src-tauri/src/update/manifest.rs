//! The signed release manifest (`altharbor-manifest.json` + `.sig`, written by
//! `scripts/release/release-tool.mjs`). Nothing is downloaded before it verifies: the signature
//! is checked over the exact bytes first, then every field.

use serde::{Deserialize, Serialize};

use super::crypto::{unhex, verify_p256};
use crate::error::{AppError, Result};

/// Signed before the manifest bytes, so this signature can't pass as any other AltHarbor signature.
pub const DOMAIN: &[u8] = b"altharbor-manifest-v1\n";
pub const FORMAT: &str = "altharbor-manifest-v1";
pub const PRODUCT: &str = "AltHarbor";
pub const PLATFORM: &str = "windows-x64";
pub const MAX_MANIFEST: u64 = 64_000;
pub const MAX_SIG: u64 = 256;
pub const MAX_EXE: u64 = 200_000_000;
const MAX_NOTES: usize = 200;
const MAX_NOTE: usize = 600;

/// Who a manifest must come from and what it must be newer than.
pub struct Trust<'a> {
    pub public: &'a [u8; 64],
    pub key_id: &'a str,
    pub channel: &'a str,
    /// Only test channels accept a test key (`key_purpose: "test"`).
    pub allow_test_key: bool,
    pub current_version: &'a str,
    pub current_schema: i64,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    pub added: Vec<String>,
    pub improved: Vec<String>,
    pub fixed: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    product: String,
    channel: String,
    platform: String,
    version: String,
    schema: i64,
    released: String,
    notes: Notes,
    file: RawFile,
    key_id: String,
    key_purpose: String,
}

/// A manifest whose signature and fields checked out.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    /// The database `user_version` this release migrates to.
    pub schema: i64,
    pub released: String,
    pub notes: Notes,
    pub file_name: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, PartialEq)]
pub enum Verified {
    Newer(Manifest),
    /// Signed and valid, but not newer than this build: nothing is offered.
    NotNewer(String),
}

pub fn exe_name(version: &str) -> String {
    format!("altharbor-{version}-windows-x64.exe")
}

/// `(major, minor, patch)` of a plain `X.Y.Z` (no `v`, no pre-release, at most 5 digits each).
pub fn version_key(s: &str) -> Option<(u64, u64, u64)> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0'))) {
        return None;
    }
    Some((parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?))
}

pub fn is_newer(current: &str, candidate: &str) -> bool {
    matches!((version_key(current), version_key(candidate)), (Some(c), Some(n)) if n > c)
}

fn refused(why: &str) -> AppError {
    log::warn!("update manifest refused: {why}");
    AppError::Invalid(tr!("The update was refused: its release information didn't check out ({why}). Nothing was downloaded.", why = why))
}

/// Checks `sig_text` (base64 of 64 bytes) over `DOMAIN` + `bytes`, then every field.
pub fn verify(bytes: &[u8], sig_text: &[u8], t: &Trust) -> Result<Verified> {
    if bytes.len() as u64 > MAX_MANIFEST || sig_text.len() as u64 > MAX_SIG {
        return Err(refused("too large"));
    }
    let sig = std::str::from_utf8(sig_text).ok().and_then(super::base64).filter(|s| s.len() == 64).ok_or_else(|| refused("malformed signature"))?;
    let signed = [DOMAIN, bytes].concat();
    if !verify_p256(t.public, &signed, &sig) {
        return Err(refused("signature"));
    }
    let m: Raw = serde_json::from_slice(bytes).map_err(|e| refused(&format!("unreadable: {}", e.classify() as u8)))?;
    if m.format != FORMAT || m.product != PRODUCT || m.platform != PLATFORM {
        return Err(refused("not an AltHarbor Windows x64 manifest"));
    }
    if m.channel != t.channel {
        return Err(refused("another channel"));
    }
    let purpose_ok = match m.key_purpose.as_str() {
        "release" => m.key_id.starts_with("ah-"),
        "test" => t.allow_test_key && m.key_id.starts_with("test-"),
        _ => false,
    };
    if m.key_id != t.key_id || !purpose_ok {
        return Err(refused("key id"));
    }
    if version_key(&m.version).is_none() {
        return Err(refused("version"));
    }
    if !is_newer(t.current_version, &m.version) {
        return Ok(Verified::NotNewer(m.version));
    }
    if m.schema < t.current_schema || m.schema > t.current_schema + 100 {
        return Err(refused("database version"));
    }
    let date = m.released.as_bytes();
    if date.len() != 10 || date[4] != b'-' || date[7] != b'-' || !date.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return Err(refused("release date"));
    }
    let n = &m.notes;
    let all: Vec<&String> = n.added.iter().chain(&n.improved).chain(&n.fixed).chain(&n.removed).collect();
    if all.len() > MAX_NOTES || all.iter().any(|s| s.trim().is_empty() || s.chars().count() > MAX_NOTE) {
        return Err(refused("release notes"));
    }
    if m.file.name != exe_name(&m.version) {
        return Err(refused("file name"));
    }
    if m.file.size == 0 || m.file.size > MAX_EXE {
        return Err(refused("file size"));
    }
    let sha256 = unhex::<32>(&m.file.sha256).ok_or_else(|| refused("file hash"))?;
    Ok(Verified::Newer(Manifest { version: m.version, schema: m.schema, released: m.released, notes: m.notes, file_name: m.file.name, size: m.file.size, sha256 }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::update::crypto::{TestKey, hex, sha256};
    use serde_json::{Value, json};

    pub fn manifest_json(version: &str, key_id: &str, purpose: &str) -> Value {
        json!({
            "format": FORMAT, "product": PRODUCT, "channel": "stable", "platform": PLATFORM,
            "version": version, "schema": 9, "released": "2026-11-14",
            "notes": { "added": ["Synthetic."], "improved": [], "fixed": [], "removed": [] },
            "file": { "name": exe_name(version), "size": 4096, "sha256": hex(&sha256(b"synthetic")) },
            "key_id": key_id, "key_purpose": purpose,
        })
    }

    pub fn signed(k: &TestKey, v: &Value) -> (Vec<u8>, Vec<u8>) {
        let bytes = serde_json::to_vec_pretty(v).unwrap();
        let sig = k.sign(&[DOMAIN, &bytes].concat());
        (bytes, super::super::base64_encode(&sig).into_bytes())
    }

    fn trust<'a>(public: &'a [u8; 64], key_id: &'a str) -> Trust<'a> {
        Trust { public, key_id, channel: "stable", allow_test_key: true, current_version: "0.1.0", current_schema: 9 }
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.1.0", "0.2.0") && is_newer("0.9.9", "0.10.0") && is_newer("1.2.3", "1.2.4"));
        assert!(!is_newer("0.2.0", "0.2.0") && !is_newer("0.2.0", "0.1.9"));
        for bad in ["v0.2.0", "0.2", "0.2.0-beta", "00.2.0", "0.2.0.0", "", "1.2.x", "123456.0.0"] {
            assert!(version_key(bad).is_none(), "{bad}");
            assert!(!is_newer("0.1.0", bad), "{bad}");
        }
        assert!(version_key(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn a_valid_manifest_verifies() {
        let k = TestKey::new();
        let (b, s) = signed(&k, &manifest_json("0.2.0", "test-0000000000000000", "test"));
        let pk = k.public();
        let Verified::Newer(m) = verify(&b, &s, &trust(&pk, "test-0000000000000000")).unwrap() else { panic!() };
        assert_eq!((m.version.as_str(), m.size, m.schema, m.file_name.as_str()), ("0.2.0", 4096, 9, "altharbor-0.2.0-windows-x64.exe"));
        assert_eq!(m.sha256, sha256(b"synthetic"));
    }

    #[test]
    fn every_refusal() {
        let k = TestKey::new();
        let pk = k.public();
        let id = "test-0000000000000000";
        let base = manifest_json("0.2.0", id, "test");
        let edit = |f: &dyn Fn(&mut Value)| {
            let mut v = base.clone();
            f(&mut v);
            v
        };
        let cases: Vec<(&str, Value)> = vec![
            ("product", edit(&|v| v["product"] = "RoALT".into())),
            ("platform", edit(&|v| v["platform"] = "windows-arm64".into())),
            ("format", edit(&|v| v["format"] = "altharbor-manifest-v2".into())),
            ("channel", edit(&|v| v["channel"] = "beta".into())),
            ("key id", edit(&|v| v["key_id"] = "test-ffffffffffffffff".into())),
            ("purpose", edit(&|v| v["key_purpose"] = "release".into())),
            ("version", edit(&|v| v["version"] = "v0.2.0".into())),
            ("schema down", edit(&|v| v["schema"] = 8.into())),
            ("date", edit(&|v| v["released"] = "yesterday".into())),
            ("file name", edit(&|v| v["file"]["name"] = "altharbor.exe".into())),
            ("size 0", edit(&|v| v["file"]["size"] = 0.into())),
            ("size cap", edit(&|v| v["file"]["size"] = (MAX_EXE + 1).into())),
            ("hash", edit(&|v| v["file"]["sha256"] = "abc".into())),
            ("unknown field", edit(&|v| v["extra"] = true.into())),
            ("empty note", edit(&|v| v["notes"]["fixed"] = json!([" "]))),
        ];
        for (what, v) in cases {
            let (b, s) = signed(&k, &v);
            assert!(verify(&b, &s, &trust(&pk, id)).is_err(), "{what}");
        }
        // Equal or older: valid, but never offered.
        for v in ["0.1.0", "0.0.9"] {
            let (b, s) = signed(&k, &manifest_json(v, id, "test"));
            assert_eq!(verify(&b, &s, &trust(&pk, id)).unwrap(), Verified::NotNewer(v.into()));
        }
        // A test key on a channel that doesn't allow one.
        let (b, s) = signed(&k, &base);
        assert!(verify(&b, &s, &Trust { allow_test_key: false, ..trust(&pk, id) }).is_err());
        // Signature: another key, a changed byte, no domain prefix, garbage.
        assert!(verify(&b, &s, &trust(&TestKey::new().public(), id)).is_err());
        let mut changed = b.clone();
        changed[10] ^= 1;
        assert!(verify(&changed, &s, &trust(&pk, id)).is_err());
        let bare = super::super::base64_encode(&k.sign(&b)).into_bytes();
        assert!(verify(&b, &bare, &trust(&pk, id)).is_err(), "signed without the domain prefix");
        assert!(verify(&b, b"not base64!", &trust(&pk, id)).is_err());
        // Positive control for the loop above.
        assert!(verify(&b, &s, &trust(&pk, id)).is_ok());
    }

    /// Audit 2026-11-16: the release tool's verifier and this one are run over the same signed
    /// manifests (scripts/release/release-tool.test.mjs reads the same file), so a difference
    /// between the two shows up in a test instead of in a release the app refuses.
    #[test]
    fn audit_the_shared_signed_manifests_get_the_verdicts_the_release_tool_gives() {
        let path = format!("{}/../docs/research/fixtures/manifest-cases.json", env!("CARGO_MANIFEST_DIR"));
        let f: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let public = unhex::<64>(f["public"].as_str().unwrap()).unwrap();
        let t = trust(&public, f["key_id"].as_str().unwrap());
        let cases = f["cases"].as_array().unwrap();
        assert!(cases.len() >= 20);
        let mut wrong = Vec::new();
        for c in cases {
            let bytes = super::super::base64(c["manifest"].as_str().unwrap()).unwrap();
            let got = match verify(&bytes, c["sig"].as_str().unwrap().as_bytes(), &t) {
                Ok(Verified::Newer(_)) => "ok",
                _ => "refuse",
            };
            // `tool-only-refuse`: stricter in the tool on purpose (see the file's note).
            let want = if c["expect"] == "refuse" { "refuse" } else { "ok" };
            if got != want {
                wrong.push(format!("{}: {got}", c["name"].as_str().unwrap()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The manifest the Node release tool signed (test key, synthetic exe) passes this verifier.
    #[test]
    fn the_release_tool_manifest_verifies_here() {
        let path = format!("{}/../docs/research/fixtures/release-tool-manifest-vector.json", env!("CARGO_MANIFEST_DIR"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let public = unhex::<64>(v["public"].as_str().unwrap()).unwrap();
        let bytes = super::super::base64(v["manifest"].as_str().unwrap()).unwrap();
        let t = trust(&public, v["key_id"].as_str().unwrap());
        let Verified::Newer(m) = verify(&bytes, v["sig"].as_str().unwrap().as_bytes(), &t).unwrap() else { panic!() };
        assert_eq!(m.version, "0.2.0");
        assert!(verify(&bytes, v["sig"].as_str().unwrap().as_bytes(), &Trust { allow_test_key: false, ..t }).is_err());
    }
}
