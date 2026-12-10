//! Password-protected `.altharbor` backup files (portable: no DPAPI). Older `.roalt` files open too: the name is not checked.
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
    // Absent in backups from before pin to top: the account's pin stays then.
    #[serde(default)]
    pub pinned: Option<bool>,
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
/// `CREATE_NEW`) in the same folder, then replaces `path` with one rename (`MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING`). On any failure `path` keeps its old content and only that temporary
/// file is removed: other files beside `path` are never touched.
///
/// A rename keeps the moved file's own permissions, so the temporary file gets the existing
/// destination's DACL before any content is written: a file the user locked down stays locked down
/// after a save, and the content is never readable by more accounts than the file it replaces, even
/// left behind by a crash.
/// A new file gets the folder's inherited permissions, as any new file there would.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let (tmp, mut file) = open_temp(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let res = written.and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// Creates `write_atomic`'s temporary file beside `path` (unique name, never an existing file) and,
/// when `path` exists, gives it `path`'s DACL. The file is still empty when this returns. If the
/// permissions can't be set, the temporary file is removed and nothing else is touched.
fn open_temp(path: &Path) -> std::io::Result<(std::path::PathBuf, fs::File)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, WRITE_DAC};

    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name to write"))?;
    let mut tmp_name = name.to_owned();
    tmp_name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let tmp = path.with_file_name(tmp_name);
    let dest_sd = destination_dacl(path)?;
    let file = fs::OpenOptions::new().write(true).create_new(true).access_mode(FILE_GENERIC_WRITE.0 | WRITE_DAC.0).open(&tmp)?;
    if let Some(sd) = dest_sd.as_deref()
        && let Err(e) = keep_permissions(&file, sd)
    {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok((tmp, file))
}

/// The existing destination's security descriptor (its DACL and whether it is protected from
/// inheritance), self-relative; None when there is no destination yet. A destination whose
/// permissions can't be read is an error: the save must not silently loosen them.
fn destination_dacl(path: &Path) -> std::io::Result<Option<Vec<u64>>> {
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, GetFileSecurityW, PSECURITY_DESCRIPTOR};
    use windows::core::HSTRING;

    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let name = HSTRING::from(path.as_os_str());
    let mut needed = 0u32;
    // SAFETY: a null buffer of length 0 only asks for the size needed.
    let _ = unsafe { GetFileSecurityW(&name, DACL_SECURITY_INFORMATION.0, None, 0, &mut needed) };
    if needed == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // u64 storage keeps the self-relative descriptor aligned.
    let mut sd = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `sd` holds at least `needed` bytes and outlives the call.
    unsafe { GetFileSecurityW(&name, DACL_SECURITY_INFORMATION.0, Some(PSECURITY_DESCRIPTOR(sd.as_mut_ptr().cast())), (sd.len() * 8) as u32, &mut needed) }
        .ok()
        .map_err(std::io::Error::from)?;
    Ok(Some(sd))
}

/// Gives `file` the DACL of descriptor `sd`, protected from inheritance or not as `sd` is.
/// SetSecurityInfo keeps the explicit entries, takes the inherited ones from the folder and marks
/// the DACL auto-inherited, as for any file there, so later changes to the folder still reach it.
fn keep_permissions(file: &fs::File, sd: &[u64]) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        SE_DACL_PROTECTED, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };

    let sd = PSECURITY_DESCRIPTOR(sd.as_ptr() as *mut _);
    let (mut control, mut revision) = (0u16, 0u32);
    let (mut present, mut defaulted) = (Default::default(), Default::default());
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `sd` is a valid self-relative descriptor that outlives these calls; the DACL pointer
    // points into it.
    unsafe {
        GetSecurityDescriptorControl(sd, &mut control, &mut revision).map_err(std::io::Error::from)?;
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted).map_err(std::io::Error::from)?;
    }
    let inheritance = if control & SE_DACL_PROTECTED.0 != 0 { PROTECTED_DACL_SECURITY_INFORMATION } else { UNPROTECTED_DACL_SECURITY_INFORMATION };
    // SAFETY: the handle is open with WRITE_DAC; `dacl` (null for a destination with no DACL) lives in `sd`.
    unsafe { SetSecurityInfo(HANDLE(file.as_raw_handle()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | inheritance, None, None, Some(dacl), None) }
        .ok()
        .map_err(std::io::Error::from)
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

    /// The DACL read back through an open file handle (self-relative descriptor bytes).
    fn handle_dacl(file: &fs::File) -> Vec<u64> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Security::{DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, PSECURITY_DESCRIPTOR};
        let h = HANDLE(file.as_raw_handle());
        let mut needed = 0u32;
        // SAFETY: size query with no buffer; then a buffer of at least `needed` bytes that outlives the call.
        let _ = unsafe { GetKernelObjectSecurity(h, DACL_SECURITY_INFORMATION.0, None, 0, &mut needed) };
        assert!(needed > 0, "the handle's descriptor size could not be read");
        let mut sd = vec![0u64; (needed as usize).div_ceil(8)];
        unsafe { GetKernelObjectSecurity(h, DACL_SECURITY_INFORMATION.0, Some(PSECURITY_DESCRIPTOR(sd.as_mut_ptr().cast())), (sd.len() * 8) as u32, &mut needed) }.unwrap();
        sd
    }

    #[test]
    fn the_temporary_file_has_the_destinations_permissions_before_any_data() {
        let dir = std::env::temp_dir().join(format!("altharbor-write-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inherited = dir.join("inherited.txt");
        let locked = dir.join("locked recovery code.txt");
        let fresh = dir.join("not yet saved.txt");
        let plain = dir.join("plain new file.txt");
        fs::write(&inherited, b"old fictional report").unwrap();
        fs::write(&locked, b"old fictional code").unwrap();
        fs::write(&plain, b"").unwrap();
        let user = std::env::var("USERNAME").unwrap();
        let locked_ok = std::process::Command::new("icacls")
            .arg(&locked)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:F")])
            .output()
            .unwrap()
            .status
            .success();

        let mut seen = Vec::new();
        for dest in [&inherited, &locked, &fresh] {
            let (tmp, file) = open_temp(dest).unwrap();
            // Read through the writer's own handle, before a single byte is written.
            let (len, dacl) = (file.metadata().unwrap().len(), handle_dacl(&file));
            drop(file);
            fs::remove_file(&tmp).unwrap();
            seen.push((len, dacl));
        }
        let want = [destination_dacl(&inherited).unwrap().unwrap(), destination_dacl(&locked).unwrap().unwrap(), destination_dacl(&plain).unwrap().unwrap()];
        let left = temp_files_beside(&inherited) + temp_files_beside(&locked) + temp_files_beside(&fresh);
        fs::remove_dir_all(&dir).unwrap();

        assert!(locked_ok, "icacls set up the locked file");
        assert_ne!(want[0], want[1], "the inherited and locked files really differ");
        assert!(seen.iter().all(|(len, _)| *len == 0), "checked before any data was written");
        assert_eq!(seen[0].1, want[0], "over an inherited file: the same inherited permissions");
        assert_eq!(seen[1].1, want[1], "over a locked-down file: the same locked-down permissions");
        assert_eq!(seen[2].1, want[2], "a new file: the folder's permissions, as any new file there");
        assert_eq!(left, 0);
    }

    #[test]
    fn replacing_keeps_the_destinations_own_permissions() {
        let dir = std::env::temp_dir().join(format!("altharbor-write-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inherited = dir.join("inherited.txt");
        let locked = dir.join("locked recovery code.txt");
        fs::write(&inherited, b"old fictional report").unwrap();
        fs::write(&locked, b"old fictional code").unwrap();
        // The user locks the file to their own account: inheritance off, one explicit entry.
        let user = std::env::var("USERNAME").unwrap();
        let ok = std::process::Command::new("icacls")
            .arg(&locked)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:F")])
            .output()
            .unwrap()
            .status
            .success();
        let before = (destination_dacl(&inherited).unwrap(), destination_dacl(&locked).unwrap());
        let res = (write_atomic(&inherited, b"new fictional report"), write_atomic(&locked, b"new fictional code"));
        let after = (destination_dacl(&inherited).unwrap(), destination_dacl(&locked).unwrap());
        let text = fs::read(&locked).ok();
        let left = temp_files_beside(&inherited) + temp_files_beside(&locked);
        fs::remove_dir_all(&dir).unwrap();

        assert!(ok, "icacls set up the locked file");
        res.0.unwrap();
        res.1.unwrap();
        assert_ne!(before.0, before.1, "the two files really have different permissions");
        assert_eq!(after.0, before.0, "an inherited file keeps its inherited permissions");
        assert_eq!(after.1, before.1, "a locked-down file stays locked down");
        assert_eq!(text.as_deref(), Some(b"new fictional code".as_slice()));
        assert_eq!(left, 0);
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

    #[test]
    fn pinned_is_kept_and_an_older_backup_leaves_it_alone() {
        let acct = |extra: &str| -> BackupAccount {
            serde_json::from_str(&format!(
                r#"{{"userId":1,"username":"u","displayName":"U","alias":"","notes":"","color":null,"favourite":false,"sortOrder":0,"groups":[],"cookie":"c"{extra}}}"#
            ))
            .unwrap()
        };
        assert_eq!(acct("").pinned, None, "a backup from before pinning says nothing about it");
        assert_eq!(acct(r#","pinned":true"#).pinned, Some(true));
        assert_eq!(acct(r#","pinned":false"#).pinned, Some(false));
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
                pinned: Some(true),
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
        // Every backup is written at the default cost, and the test cost is cheaper still.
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
