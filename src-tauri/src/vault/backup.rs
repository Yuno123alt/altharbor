//! Password-protected `.roalt` backup files (portable: no DPAPI).
//!
//! Layout: `b"ROALTBK1" | m_kib u32le | t u32le | p u32le | salt[16] | seal(key, header, json)`
//! where `header` is every byte before the sealed part and `key = Argon2id(password, salt)`.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{Kdf, master};
use crate::error::{AppError, Result};

pub const MAGIC: &[u8; 8] = b"ROALTBK1";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPayload {
    pub version: u32,
    pub exported_at: i64,
    pub accounts: Vec<BackupAccount>,
    pub groups: Vec<BackupGroup>,
    #[serde(default)]
    pub favourites: Vec<BackupFavourite>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFavourite {
    pub name: String,
    pub target: crate::model::LaunchTarget,
    pub user_ids: Vec<i64>,
    pub in_tray: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupAccount {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub alias: String,
    pub notes: String,
    pub color: Option<String>,
    pub favourite: bool,
    pub sort_order: i64,
    /// Group names.
    pub groups: Vec<String>,
    pub cookie: Zeroizing<String>,
    // Absent in backups from before 0.7; `allow_disconnect` always there after that.
    #[serde(default)]
    pub allow_disconnect: Option<bool>,
    #[serde(default)]
    pub launch_args: Option<String>,
    #[serde(default)]
    pub discord_muted: bool,
    #[serde(default)]
    pub fps_cap: Option<u32>,
    #[serde(default)]
    pub full_quality: bool,
    #[serde(default)]
    pub main: bool,
    // Absent in backups from before custom FFlags: the account's own flags stay then.
    #[serde(default)]
    pub custom_flags: Option<std::collections::BTreeMap<String, String>>,
    // AltHarbor: the account's Roblox password when one is stored (signup assistant).
    #[serde(default)]
    pub password: Option<Zeroizing<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupGroup {
    pub name: String,
    pub color: Option<String>,
    pub sort_order: i64,
}

const HEADER_LEN: usize = MAGIC.len() + 3 * 4 + 16;
/// Nonce and tag around the sealed JSON.
const SEAL_OVERHEAD: usize = 12 + 16;
/// Caps on the file's own KDF cost, so a crafted file cannot eat the machine. Backups are written at
/// the default cost (64 MiB, 3 passes, 4 lanes); the caps leave 4x that memory and work for a future
/// writer and refuse anything more before any key derivation starts.
const MAX_M_KIB: u32 = 4 * master::DEFAULT_M_KIB;
const MAX_T: u32 = 12;
const MAX_P: u32 = 16;
const MAX_WORK: u64 = 4 * master::DEFAULT_M_KIB as u64 * master::DEFAULT_T as u64;

fn cost_ok(kdf: &Kdf) -> bool {
    kdf.m_kib <= MAX_M_KIB && kdf.t <= MAX_T && kdf.p <= MAX_P && kdf.m_kib as u64 * kdf.t as u64 <= MAX_WORK
}

/// Writes atomically (temp file in the same folder, then rename).
pub fn write(path: &Path, password: &str, payload: &BackupPayload) -> Result<()> {
    let kdf = master::new_kdf();
    let mut out = MAGIC.to_vec();
    for v in [kdf.m_kib, kdf.t, kdf.p] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&kdf.salt);
    let json = Zeroizing::new(
        serde_json::to_vec(payload).map_err(|e| {
            log::warn!("could not encode the backup ({:?})", e.classify());
            AppError::Internal(tr!("Could not encode the backup."))
        })?,
    );
    let key = master::derive_key(password, &kdf)?;
    let sealed = master::seal(&key, &out, &json)?;
    out.extend_from_slice(&sealed);
    write_atomic(path, &out)
}

/// `WrongPassword` when the password (or file) does not authenticate,
/// `Invalid("This isn't a AltHarbor backup.")` on a bad magic / truncated file.
pub fn read(path: &Path, password: &str) -> Result<BackupPayload> {
    let not_backup = || AppError::Invalid(tr!("This isn't a AltHarbor backup."));
    // About 2 KB per account: far above anyone's vault, and it isn't all read into memory first.
    if fs::metadata(path)?.len() > 64 << 20 {
        return Err(not_backup());
    }
    let bytes = fs::read(path)?;
    if bytes.len() < HEADER_LEN + SEAL_OVERHEAD || !bytes.starts_with(MAGIC) {
        log::debug!("not a backup: bad magic or truncated ({} bytes)", bytes.len());
        return Err(not_backup());
    }
    let (header, sealed) = bytes.split_at(HEADER_LEN);
    let word = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
    let kdf = Kdf { m_kib: word(8), t: word(12), p: word(16), salt: header[20..].to_vec() };
    if !cost_ok(&kdf) {
        log::debug!("not a backup: absurd KDF cost (m {} KiB, t {}, p {})", kdf.m_kib, kdf.t, kdf.p);
        return Err(not_backup());
    }
    let key = master::derive_key(password, &kdf).map_err(|e| {
        log::debug!("not a backup: key derivation failed: {e}");
        not_backup()
    })?;
    let json = master::open(&key, header, sealed).map_err(|_| AppError::WrongPassword)?;
    // The serde error could quote a cookie: only where it broke is logged.
    serde_json::from_slice(&json).map_err(|e| {
        log::warn!("backup payload unreadable ({:?} at {}:{})", e.classify(), e.line(), e.column());
        not_backup()
    })
}

/// Writes `bytes` to `path` through a temporary file that only this call creates (a unique name,
/// opened with `create_new`) in the same folder, then replaces `path` with one rename
/// (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` on Windows). On any failure `path` keeps its old
/// content and only that temporary file is removed: other files beside `path` are never touched.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name to write"))?;
    let mut tmp_name = name.to_owned();
    tmp_name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let tmp = path.with_file_name(tmp_name);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let res = written.and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PASSWORD: &str = "backup pass";

    fn tmp_path() -> PathBuf {
        std::env::temp_dir().join(format!("roalt-test-{}.roalt", uuid::Uuid::new_v4()))
    }

    /// Temporary files `write_atomic` left beside `path` (named `<file name>.<id>.tmp`).
    fn temp_files_beside(path: &Path) -> usize {
        let prefix = format!("{}.", path.file_name().unwrap().to_string_lossy());
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with(&prefix) && n.ends_with(".tmp")
            })
            .count()
    }

    #[test]
    fn writing_replaces_an_existing_destination() {
        let dir = std::env::temp_dir().join(format!("altharbor-write-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("Reef.txt");
        fs::write(&path, b"old fictional report").unwrap();
        let res = write_atomic(&path, b"new fictional report");
        let now = fs::read(&path).ok();
        let left = temp_files_beside(&path);
        fs::remove_dir_all(&dir).unwrap();

        res.unwrap();
        assert_eq!(now.as_deref(), Some(b"new fictional report".as_slice()));
        assert_eq!(left, 0, "no temporary file is left behind");
    }

    #[test]
    fn a_failed_replace_keeps_the_destination_and_removes_only_its_own_temp_file() {
        let dir = std::env::temp_dir().join(format!("altharbor-write-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        // A folder where the file should go: the final rename fails after the temp file is written.
        let path = dir.join("Reef.roalt");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside.txt"), b"fictional").unwrap();
        let sibling = dir.join("Reef.roalt.tmp");
        fs::write(&sibling, b"fictional user's existing file").unwrap();
        let res = write_atomic(&path, b"export");
        let inside = fs::read(path.join("inside.txt")).ok();
        let kept = fs::read(&sibling).ok();
        let left = temp_files_beside(&path);
        fs::remove_dir_all(&dir).unwrap();

        assert!(res.is_err());
        assert_eq!(inside.as_deref(), Some(b"fictional".as_slice()), "the destination is untouched");
        assert_eq!(kept.as_deref(), Some(b"fictional user's existing file".as_slice()));
        assert_eq!(left, 1, "only the user's own Reef.roalt.tmp remains; this call removed its temp file");
    }

    #[test]
    fn competing_writes_never_share_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("altharbor-write-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("Reef.roalt");
        let bodies: Vec<Vec<u8>> = (0..8u8).map(|i| vec![b'a' + i; 64 * 1024]).collect();
        let results: Vec<bool> = std::thread::scope(|s| {
            let handles: Vec<_> = bodies
                .iter()
                .map(|b| {
                    let path = &path;
                    s.spawn(move || (0..10).map(|_| write_atomic(path, b).is_ok()).filter(|ok| *ok).count() > 0)
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let last = fs::read(&path).unwrap();
        let left = temp_files_beside(&path);
        fs::remove_dir_all(&dir).unwrap();

        // A rename can lose a race to another writer replacing the same file; such a write reports an
        // error. Every write that finished left one writer's whole content, and no temp file remains.
        assert!(results.iter().all(|ok| *ok), "each writer finished at least one write");
        assert!(bodies.contains(&last), "the file holds one writer's complete content, never a mix");
        assert_eq!(left, 0, "no temporary file is left behind");
    }

    fn sample() -> BackupPayload {
        BackupPayload {
            favourites: Vec::new(),
            version: 1,
            exported_at: 1_700_000_000,
            accounts: vec![BackupAccount {
                user_id: 42,
                username: "builder".into(),
                display_name: "Builder".into(),
                alias: "main".into(),
                notes: String::new(),
                color: Some("#ff0000".into()),
                favourite: true,
                sort_order: 0,
                groups: vec!["Mains".into()],
                cookie: Zeroizing::new("fake-cookie".into()),
                allow_disconnect: Some(true),
                launch_args: Some("--x".into()),
                discord_muted: true,
                fps_cap: Some(30),
                full_quality: true,
                main: true,
                custom_flags: Some([("FFlagDebugSkyGray".into(), "True".into())].into()),
                password: Some(Zeroizing::new("Pa55-word!".into())),
            }],
            groups: vec![BackupGroup { name: "Mains".into(), color: None, sort_order: 0 }],
        }
    }

    #[test]
    fn older_backups_have_no_custom_flags() {
        let mut v = serde_json::to_value(&sample().accounts[0]).unwrap();
        v.as_object_mut().unwrap().remove("customFlags");
        let a: BackupAccount = serde_json::from_value(v).unwrap();
        assert!(a.custom_flags.is_none(), "None keeps the account's own flags on import");
    }

    #[test]
    fn round_trip_and_wrong_password() {
        let path = tmp_path();
        write(&path, PASSWORD, &sample()).unwrap();
        let tmp_left = temp_files_beside(&path) > 0;
        let back = read(&path, PASSWORD);
        let wrong = read(&path, "other pass");
        let _ = fs::remove_file(&path);

        assert!(!tmp_left);
        let back = back.unwrap();
        assert_eq!((back.version, back.exported_at), (1, 1_700_000_000));
        assert_eq!(back.accounts[0].cookie.as_str(), "fake-cookie");
        assert_eq!(back.accounts[0].password.as_ref().map(|p| p.as_str()), Some("Pa55-word!"), "password round-trips");
        assert_eq!(back.accounts[0].groups, ["Mains"]);
        assert_eq!(back.accounts[0].custom_flags.as_ref().unwrap()["FFlagDebugSkyGray"], "True");
        assert_eq!(back.groups[0].name, "Mains");
        assert!(matches!(wrong, Err(AppError::WrongPassword)));
    }

    #[test]
    fn a_backup_with_the_removed_macros_still_reads() {
        let old: BackupPayload = serde_json::from_str(r#"{"version":1,"exportedAt":5,"accounts":[],"groups":[],"favourites":[],"macros":[{"name":"x","body":"Send 'w'"}]}"#).unwrap();
        assert_eq!(old.exported_at, 5);
    }

    #[test]
    fn rejects_files_that_are_not_backups() {
        let path = tmp_path();
        write(&path, PASSWORD, &sample()).unwrap();
        let good = fs::read(&path).unwrap();
        let check = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            read(&path, PASSWORD)
        };
        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        let mut absurd_cost = good.clone();
        absurd_cost[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        let rejected = [check(&bad_magic), check(&good[..30]), check(&absurd_cost), check(b"")];
        let cut_body = check(&good[..good.len() - 1]);
        let _ = fs::remove_file(&path);

        for r in rejected {
            assert!(matches!(r, Err(AppError::Invalid(m)) if m == "This isn't a AltHarbor backup."));
        }
        assert!(matches!(cut_body, Err(AppError::WrongPassword)));
    }

    #[test]
    fn kdf_cost_stays_near_what_backups_are_written_with() {
        let k = |m_kib, t, p| Kdf { m_kib, t, p, salt: vec![0; 16] };
        let d = master::DEFAULT_M_KIB;
        // Every AltHarbor and RoALT backup is written at the default cost, and the test cost is cheaper still.
        assert!(cost_ok(&k(d, master::DEFAULT_T, master::DEFAULT_P)));
        let test = master::new_kdf();
        assert!(cost_ok(&test));
        // Headroom for a future writer, but not the 1 GiB x 20 passes a crafted file could ask for before.
        assert!(cost_ok(&k(4 * d, 3, 4)) && cost_ok(&k(d, 12, 4)));
        for (m, t, p) in [(1024 * 1024, 20, 16), (8 * d, 3, 4), (4 * d, 4, 4), (d, 13, 4), (d, 3, 17), (u32::MAX, 1, 1)] {
            assert!(!cost_ok(&k(m, t, p)), "m {m} KiB, t {t}, p {p} should be refused");
        }
    }
}

#[cfg(test)]
#[test]
fn exporting_keeps_an_existing_sibling_temp_file() {
    let dir = std::env::temp_dir().join(format!("altharbor-export-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let backup = dir.join("Reef.roalt");
    let sibling = dir.join("Reef.roalt.tmp");
    fs::write(&sibling, b"fictional user's existing file").unwrap();

    let payload = BackupPayload {
        version: 1,
        exported_at: 1,
        accounts: vec![],
        groups: vec![],
        favourites: vec![],
    };
    let export = write(&backup, "fictional reef passphrase", &payload);
    let survived = fs::read(&sibling).ok();
    fs::remove_dir_all(dir).unwrap();

    export.unwrap();
    assert_eq!(survived.as_deref(), Some(b"fictional user's existing file".as_slice()));
}
