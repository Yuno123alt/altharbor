//! "Export cookies": every chosen account's cookie as `username:cookie` lines in a plain-text file
//! in `<data dir>\exports`, selected in Explorer. Anyone with the file can sign into those
//! accounts, so it goes after `DELETE_AFTER`, at the next start if AltHarbor closed first, or when the
//! user says. Only files AltHarbor wrote are ever deleted; neither cookies nor names reach the log.

use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::error::{AppError, Result};
use crate::vault::Secret;

pub const DELETE_AFTER: Duration = Duration::from_secs(10 * 60);
const DIR: &str = "exports";
const PREFIX: &str = "AltHarbor-cookies-";

/// The files this run wrote and hasn't deleted yet, newest last.
static EXPORTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn exports() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    EXPORTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `username:cookie` lines, CRLF-ended, for the accounts whose cookie could be read (pure).
/// Sized once so no growth leaves a copy of a cookie in a freed buffer (Zeroizing scrubs only the
/// live allocation). `name:cookie\r\n` is `name.len() + cookie.len() + 3`.
pub fn lines(accounts: &[(String, Secret)]) -> Zeroizing<String> {
    let total = accounts.iter().map(|(n, c)| n.len() + c.expose().len() + 3).sum();
    let mut out = Zeroizing::new(String::with_capacity(total));
    for (name, cookie) in accounts {
        out.push_str(name);
        out.push(':');
        out.push_str(cookie.expose());
        out.push_str("\r\n");
    }
    out
}

/// `AltHarbor-cookies-YYYYMMDD-HHMMSS.txt`, in local time (pure).
fn file_name(t: (u16, u16, u16, u16, u16, u16)) -> String {
    let (y, mo, d, h, mi, s) = t;
    format!("{PREFIX}{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.txt")
}

fn local_now() -> (u16, u16, u16, u16, u16, u16) {
    // SAFETY: GetLocalTime only fills the SYSTEMTIME it returns.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// An export file AltHarbor names: `AltHarbor-cookies-*.txt`, or a `.txt.tmp` left by a write that crashed
/// before the atomic rename (pure).
fn is_export(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(PREFIX) && (n.ends_with(".txt") || n.ends_with(".txt.tmp")))
}

/// CREATE_NEW applies the protected DACL while creating the empty file and refuses existing links.
fn private_file(path: &Path) -> windows::core::Result<std::fs::File> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::*;
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, Owned};

    // SAFETY: both variable-length structures have aligned backing storage for the maximum SID.
    // The token, SID, ACL and descriptor outlive CreateFileW, which copies the security settings.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        let mut user = [0usize; (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>())];
        let mut used = 0;
        GetTokenInformation(*token, TokenUser, Some(user.as_mut_ptr().cast()), size_of_val(&user) as u32, &mut used)?;
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut acl_buf = [0u32; (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
        let acl = acl_buf.as_mut_ptr().cast::<ACL>();
        InitializeAcl(acl, size_of_val(&acl_buf) as u32, ACL_REVISION)?;
        AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS.0, sid)?;
        let mut storage = SECURITY_DESCRIPTOR::default();
        let sd = PSECURITY_DESCRIPTOR((&raw mut storage).cast());
        InitializeSecurityDescriptor(sd, SECURITY_DESCRIPTOR_REVISION)?;
        SetSecurityDescriptorOwner(sd, Some(sid), false)?;
        SetSecurityDescriptorDacl(sd, true, Some(acl), false)?;
        SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED)?;
        let attrs = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, ..Default::default() };
        let handle = CreateFileW(&HSTRING::from(path.as_os_str()), FILE_GENERIC_WRITE.0, FILE_SHARE_NONE, Some(&attrs), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None)?;
        Ok(std::fs::File::from_raw_handle(handle.0))
    }
}

/// Writes `text` to a new export file and remembers it; returns its path.
pub fn write(data_dir: &Path, text: &str) -> Result<PathBuf> {
    write_named(data_dir, text, file_name(local_now()))
}

fn win32_io(e: windows::core::Error) -> io::Error {
    windows::Win32::Foundation::WIN32_ERROR::from_error(&e)
        .map_or_else(|| io::Error::from(e), |code| io::Error::from_raw_os_error(code.0 as i32))
}

fn require_persistent_acls(flags: u32) -> io::Result<()> {
    use windows::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
    if flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "The export folder must support Windows file permissions."));
    }
    Ok(())
}

fn write_named(data_dir: &Path, text: &str, name: String) -> Result<PathBuf> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetVolumeInformationByHandleW, MoveFileW};
    use windows::core::HSTRING;

    let dir = data_dir.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let canonical_dir = dir.canonicalize()?;
    let tmp = canonical_dir.join(format!("{PREFIX}{}.txt.tmp", uuid::Uuid::new_v4()));
    let mut file = private_file(&tmp).map_err(win32_io)?;
    let publish = || -> io::Result<PathBuf> {
        let mut flags = 0;
        // FAT can silently ignore the creation DACL. Check the open file's volume before writing.
        unsafe { GetVolumeInformationByHandleW(HANDLE(file.as_raw_handle()), None, None, None, Some(&mut flags), None) }.map_err(win32_io)?;
        require_persistent_acls(flags)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        let mut candidate = name.clone();
        let mut suffix = 2u64;
        loop {
            let path = canonical_dir.join(&candidate);
            // MoveFileW never replaces an existing export, even when two exports finish together.
            match unsafe { MoveFileW(&HSTRING::from(tmp.as_os_str()), &HSTRING::from(path.as_os_str())) }.map_err(win32_io) {
                Ok(()) => return Ok(dir.join(candidate)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    candidate = name.replace(".txt", &format!("-{suffix}.txt"));
                    suffix += 1;
                }
                Err(e) => return Err(e),
            }
        }
    };
    let path = publish().inspect_err(|_| { remove(&tmp); })?;
    exports().push(path.clone());
    Ok(path)
}

/// Deletes `path` if this run wrote it and it's still there.
pub fn forget(path: &Path) {
    let mut list = exports();
    // Kept when it couldn't be deleted, for Delete now and the next start's sweep.
    if let Some(i) = list.iter().position(|p| p == path)
        && remove(&list[i])
    {
        list.remove(i);
    }
}

/// Deletes every file this run wrote; how many there were.
pub fn delete_all() -> Result<usize> {
    let mut list = exports();
    let deleted = delete_from(&mut list);
    if !list.is_empty() {
        return Err(AppError::Invalid(tr!("An export file couldn't be deleted: it may be open in another program. Close it and try again.")));
    }
    Ok(deleted)
}

/// Deletes the files in `list`; how many went. What couldn't be deleted stays in `list`.
fn delete_from(list: &mut Vec<PathBuf>) -> usize {
    let before = list.len();
    list.retain(|p| !remove(p));
    before - list.len()
}

/// The newest file this run wrote that is still there.
pub fn newest() -> Option<PathBuf> {
    exports().iter().rev().find(|p| p.is_file()).cloned()
}

/// True when the file is gone (deleted now, or already).
fn remove(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => {
            log::info!("cookie export deleted");
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            log::warn!("could not delete a cookie export: {e}");
            false
        }
    }
}

/// At start: the export files a closed AltHarbor left behind, nothing else in the folder.
pub fn sweep(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir.join(DIR)) else { return };
    for p in entries.filter_map(|e| Some(e.ok()?.path())) {
        if p.is_file() && is_export(&p) {
            let _ = remove(&p);
        }
    }
}

/// Refused when no account had a cookie to export.
pub fn none_to_export() -> AppError {
    AppError::Invalid(tr!("None of these accounts has a cookie to export."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_private_acl(path: &Path) {
        let acl = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", r#"
                $ErrorActionPreference = 'Stop'
                $acl = [System.IO.File]::GetAccessControl($env:EXPORT_TEST_PATH)
                $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
                $rules = $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])
                if (!$acl.AreAccessRulesProtected -or $rules.Count -ne 1 -or
                    $rules[0].IdentityReference -ne $sid -or $rules[0].IsInherited -or
                    $rules[0].AccessControlType -ne 'Allow' -or $rules[0].FileSystemRights -ne 'FullControl') { exit 1 }
            "#])
            .env("EXPORT_TEST_PATH", path)
            .output().unwrap();
        assert!(acl.status.success(), "export must have a protected current-user-only DACL: {}", String::from_utf8_lossy(&acl.stderr));
    }

    #[test]
    fn refuses_volumes_without_persistent_acls() {
        use windows::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
        assert_eq!(require_persistent_acls(!FILE_PERSISTENT_ACLS).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(require_persistent_acls(FILE_PERSISTENT_ACLS).is_ok());
    }

    #[test]
    fn staging_file_has_private_acl_before_first_write_and_refuses_existing_files() {
        let path = std::env::temp_dir().join(format!("roalt-export-{}.txt.tmp", uuid::Uuid::new_v4()));
        let file = private_file(&path).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 0);
        drop(file);
        assert_private_acl(&path);
        assert_eq!(private_file(&path).map_err(win32_io).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn lines_are_username_colon_cookie() {
        let accounts = [("bob123".to_owned(), Secret::new("TOKEN-A")), ("alice".to_owned(), Secret::new("TOKEN-B"))];
        assert_eq!(lines(&accounts).as_str(), "bob123:TOKEN-A\r\nalice:TOKEN-B\r\n");
        assert_eq!(lines(&[]).as_str(), "");
    }

    #[test]
    fn names_its_files_and_sweeps_only_those() {
        assert_eq!(file_name((2026, 11, 4, 9, 5, 7)), "AltHarbor-cookies-20261104-090507.txt");
        let d = std::env::temp_dir().join(format!("roalt-export-{}", uuid::Uuid::new_v4()));
        let dir = d.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        // A `.txt.tmp` left by a crashed write is swept too; other files are left alone.
        let (ours, tmp, other, note) = (
            dir.join("AltHarbor-cookies-20261104-090507.txt"),
            dir.join("AltHarbor-cookies-20261104-090508.txt.tmp"),
            dir.join("mine.txt"),
            dir.join("AltHarbor-cookies-x.log"),
        );
        for p in [&ours, &tmp, &other, &note] {
            std::fs::write(p, b"x").unwrap();
        }
        sweep(&d);
        let left = (ours.exists(), tmp.exists(), other.exists(), note.exists());
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(left, (false, false, true, true));
    }

    /// Audit 2026-11-16: "Delete now" said the export was deleted, and forgot the file, when
    /// Windows had refused to delete it (open in another program): the cookies stayed on disk.
    #[test]
    fn audit_an_export_that_cant_be_deleted_is_kept_track_of_not_reported_gone() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("roalt-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let (held, free) = (d.join("AltHarbor-cookies-held.txt"), d.join("AltHarbor-cookies-free.txt"));
        std::fs::write(&held, b"a:b").unwrap();
        std::fs::write(&free, b"c:d").unwrap();
        // Open elsewhere without letting others delete it (FILE_SHARE_READ only).
        let open = std::fs::OpenOptions::new().read(true).share_mode(1).open(&held).unwrap();
        let mut list = vec![held.clone(), free.clone()];
        assert_eq!(delete_from(&mut list), 1, "only the free one went");
        assert_eq!(list, vec![held.clone()], "the one still on disk is still tracked");
        assert!(held.exists() && !free.exists());
        drop(open);
        assert_eq!(delete_from(&mut list), 1, "a later try deletes it");
        assert!(list.is_empty() && !held.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn deletes_only_what_it_wrote() {
        let d = std::env::temp_dir().join(format!("roalt-export-{}", uuid::Uuid::new_v4()));
        let path = write(&d, "a:b\r\n").unwrap();
        assert_private_acl(&path);
        let second = write_named(&d, "c:d\r\n", path.file_name().unwrap().to_str().unwrap().to_owned()).unwrap();
        assert!(second.file_name().unwrap().to_str().unwrap().ends_with("-2.txt"));
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "c:d\r\n");
        forget(&second);
        let other = d.join(DIR).join("AltHarbor-cookies-not-ours.txt");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a:b\r\n");
        assert_eq!(newest().as_ref(), Some(&path));
        forget(&other);
        assert!(other.exists(), "not written by this run");
        assert!(delete_all().unwrap() >= 1);
        let left = (path.exists(), other.exists());
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(left, (false, true));
    }
}
