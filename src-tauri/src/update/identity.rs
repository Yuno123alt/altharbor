//! What a downloaded exe says it is: its PE version resource (VS_VERSIONINFO), read from the bytes
//! without loading or running the file. Mirrors `scripts/release/pe-version.mjs`.

use crate::error::{AppError, Result};

const SIG: u32 = 0xfeef_04bd;
const RT_VERSION: u32 = 16;

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

/// The bytes of the first RT_VERSION resource.
fn version_resource(b: &[u8]) -> Option<&[u8]> {
    if b.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(b, 0x3c)? as usize;
    if u32_at(b, pe)? != 0x0000_4550 {
        return None;
    }
    let count = u16_at(b, pe + 6)? as usize;
    let opt_size = u16_at(b, pe + 20)? as usize;
    let opt = pe + 24;
    let (n_dirs, dirs) = match u16_at(b, opt)? {
        0x20b => (u32_at(b, opt + 108)?, opt + 112),
        0x10b => (u32_at(b, opt + 92)?, opt + 96),
        _ => return None,
    };
    if n_dirs < 3 || count > 96 {
        return None;
    }
    let rsrc_rva = u32_at(b, dirs + 16)?;
    // No resources (as the release tool's reader has it).
    if rsrc_rva == 0 {
        return None;
    }
    let secs: Vec<(u32, u32, u32)> = (0..count)
        .map(|i| {
            let s = opt + opt_size + 40 * i;
            Some((u32_at(b, s + 12)?, u32_at(b, s + 8)?.max(u32_at(b, s + 16)?), u32_at(b, s + 20)?))
        })
        .collect::<Option<_>>()?;
    let off = |rva: u32| -> Option<usize> {
        let (va, _, raw) = secs.iter().find(|(va, size, _)| rva >= *va && rva - va < *size)?;
        let o = (*raw as usize).checked_add((rva - va) as usize)?;
        (o < b.len()).then_some(o)
    };
    let rsrc = off(rsrc_rva)?;
    let entries = |dir: usize| -> Option<Vec<(u32, u32)>> {
        let n = u16_at(b, dir + 12)? as usize + u16_at(b, dir + 14)? as usize;
        if n > 4096 {
            return None;
        }
        (0..n).map(|i| Some((u32_at(b, dir + 16 + 8 * i)?, u32_at(b, dir + 20 + 8 * i)?))).collect()
    };
    let sub = |data: u32| (data & 0x8000_0000 != 0).then(|| rsrc + (data & 0x7fff_ffff) as usize);
    let (_, ty) = *entries(rsrc)?.iter().find(|(name, _)| *name == RT_VERSION)?;
    let (_, name) = *entries(sub(ty)?)?.first()?;
    let (_, lang) = *entries(sub(name)?)?.first()?;
    if lang & 0x8000_0000 != 0 {
        return None;
    }
    let leaf = rsrc + lang as usize;
    let start = off(u32_at(b, leaf)?)?;
    let size = u32_at(b, leaf + 4)? as usize;
    b.get(start..start.checked_add(size)?)
}

struct Block<'a> {
    key: String,
    value: &'a [u8],
    children: Vec<Block<'a>>,
    end: usize,
}

const fn pad4(o: usize) -> usize {
    (o + 3) & !3
}

fn block(v: &[u8], o: usize, depth: u8) -> Option<Block<'_>> {
    if depth > 4 {
        return None;
    }
    let len = u16_at(v, o)? as usize;
    let value_len = u16_at(v, o + 2)? as usize;
    let text = u16_at(v, o + 4)? == 1;
    let end = o + len;
    if len < 6 || end > v.len() {
        return None;
    }
    let mut p = o + 6;
    let mut key = Vec::new();
    loop {
        let c = u16_at(v, p)?;
        p += 2;
        if c == 0 {
            break;
        }
        key.push(c);
        if p >= end {
            return None;
        }
    }
    p = pad4(p);
    let bytes = if text { value_len * 2 } else { value_len };
    let value = v.get(p..p + bytes).filter(|_| p + bytes <= end)?;
    p = pad4(p + bytes);
    let mut children = Vec::new();
    while p < end {
        let c = block(v, p, depth + 1)?;
        p = pad4(c.end);
        children.push(c);
    }
    Some(Block { key: String::from_utf16(&key).ok()?, value, children, end })
}

fn fixed(ms: u32, ls: u32) -> String {
    format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff)
}

#[derive(Debug, PartialEq)]
pub struct Identity {
    pub file_version: String,
    pub product_version: String,
    pub product_name: Option<String>,
    pub product_version_text: Option<String>,
    pub file_version_text: Option<String>,
}

pub fn read(exe: &[u8]) -> Option<Identity> {
    let v = version_resource(exe)?;
    let root = block(v, 0, 0)?;
    if root.key != "VS_VERSION_INFO" || root.value.len() < 52 || u32_at(root.value, 0)? != SIG {
        return None;
    }
    let f = root.value;
    let table = root.children.iter().find(|c| c.key == "StringFileInfo").and_then(|c| c.children.first());
    // The same string twice: which one is the exe's identity would be anyone's guess.
    if let Some(t) = table {
        let mut keys: Vec<&str> = t.children.iter().map(|c| c.key.as_str()).collect();
        keys.sort_unstable();
        if keys.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
    }
    let get = |k: &str| {
        let s = table?.children.iter().find(|s| s.key == k)?;
        let units: Vec<u16> = s.value.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    };
    Some(Identity {
        file_version: fixed(u32_at(f, 8)?, u32_at(f, 12)?),
        product_version: fixed(u32_at(f, 16)?, u32_at(f, 20)?),
        product_name: get("ProductName"),
        product_version_text: get("ProductVersion"),
        file_version_text: get("FileVersion"),
    })
}

/// The exe must say it is AltHarbor `version`: product name, text and numeric versions.
pub fn check(exe: &[u8], version: &str) -> Result<()> {
    let bad = |why: &str| {
        log::warn!("update: downloaded exe identity refused: {why}");
        AppError::Invalid(tr!("The downloaded update isn't AltHarbor {version} ({why}). It was deleted and nothing was installed.", version = version, why = why))
    };
    let id = read(exe).ok_or_else(|| bad("no readable version information"))?;
    let four = format!("{version}.0");
    if id.product_name.as_deref() != Some("AltHarbor") {
        return Err(bad("product name"));
    }
    if id.product_version_text.as_deref() != Some(version) || id.file_version_text.as_deref() != Some(version) || id.file_version != four || id.product_version != four {
        return Err(bad("version"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Audit 2026-11-16: the release tool's reader (scripts/release/pe-version.mjs) and this one
    /// must give the same verdict on the same crafted exes (the Node tests read the same file).
    #[test]
    fn audit_the_shared_crafted_exes_get_the_verdicts_the_release_tool_gives() {
        let path = format!("{}/../docs/research/fixtures/pe-identity-cases.json", env!("CARGO_MANIFEST_DIR"));
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(cases.len() >= 10);
        let mut wrong = Vec::new();
        for c in &cases {
            let exe = crate::update::base64(c["exe"].as_str().unwrap()).unwrap();
            let verdict = if check(&exe, c["version"].as_str().unwrap()).is_ok() { "ok" } else { "refuse" };
            if verdict != c["expect"].as_str().unwrap() {
                wrong.push(format!("{}: {verdict}", c["name"].as_str().unwrap()));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// This test binary is built from the same crate, so it carries AltHarbor's version resource.
    #[test]
    fn reads_this_builds_identity_and_refuses_others() {
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let v = env!("CARGO_PKG_VERSION");
        let id = read(&me).expect("the test binary has a version resource");
        assert_eq!(id.product_name.as_deref(), Some("AltHarbor"));
        assert_eq!(id.product_version_text.as_deref(), Some(v));
        assert!(check(&me, v).is_ok(), "positive control");
        assert!(check(&me, "9.9.9").is_err(), "another version");
        assert!(check(&me[..me.len().min(4096)], v).is_err(), "truncated");
        assert!(check(b"MZ", v).is_err());
        assert!(check(b"hello", v).is_err());
        assert!(check(&[], v).is_err());
    }

    /// The synthetic exes the release tool's tests build read the same here.
    #[test]
    fn reads_a_synthetic_pe_like_the_release_tool() {
        let path = format!("{}/../docs/research/fixtures/synthetic-pe-0.2.0.bin", env!("CARGO_MANIFEST_DIR"));
        let b = std::fs::read(path).unwrap();
        assert!(check(&b, "0.2.0").is_ok());
        assert!(check(&b, "0.1.0").is_err());
        let path = format!("{}/../docs/research/fixtures/synthetic-pe-roalt.bin", env!("CARGO_MANIFEST_DIR"));
        assert!(check(&std::fs::read(path).unwrap(), "0.2.0").is_err(), "another product name");
    }
}
