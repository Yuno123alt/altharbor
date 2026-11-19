//! File operations the switch relies on: each either happened completely or not at all.

use std::fs::File;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
use windows::core::PCWSTR;

use crate::error::Result;

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// How long a rename waits out a file that is still in use (an exe whose process is still
/// exiting, an antivirus scan).
const BUSY_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Renames `from` to `to`, replacing `to`, and returns only once the rename is on disk.
/// Same volume: atomic. Replacing an exe whose process has only just exited can be refused for a
/// moment (access denied, sharing violation): that is retried for up to 30 s.
pub fn rename_replace(from: &Path, to: &Path) -> Result<()> {
    rename_within(from, to, BUSY_LIMIT)
}

fn rename_within(from: &Path, to: &Path, limit: std::time::Duration) -> Result<()> {
    let (f, t) = (wide(from), wide(to));
    let start = std::time::Instant::now();
    loop {
        // SAFETY: both strings are NUL-terminated and live for the call.
        let r = unsafe { MoveFileExW(PCWSTR(f.as_ptr()), PCWSTR(t.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) };
        let Err(e) = r else { return Ok(()) };
        let code = e.code().0 & 0xffff;
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION: in use for now.
        if !matches!(code, 5 | 32) || start.elapsed() >= limit {
            return Err(std::io::Error::from_raw_os_error(code).into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// `bytes` into `to`: a flushed temp file renamed over it (write-through).
pub fn write_through(to: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = to.with_extension("tmp-write");
    let res = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_replace(&tmp, to)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// A flushed copy of `from` at `to` (made as `to.partial`, then renamed).
pub fn copy_flushed(from: &Path, to: &Path) -> Result<()> {
    let tmp = to.with_extension("partial-copy");
    let res = (|| {
        std::fs::copy(from, &tmp)?;
        File::options().write(true).open(&tmp)?.sync_all()?;
        rename_replace(&tmp, to)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

pub fn remove_if_exists(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_replaces_and_write_through_leaves_no_temp() {
        let d = crate::update::channel::tests::tempfile_dir("fsx");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"old").unwrap();
        rename_replace(&a, &b).unwrap();
        assert!(!a.exists() && std::fs::read(&b).unwrap() == b"new");
        write_through(&b, b"again").unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"again");
        copy_flushed(&b, &a).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"again");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "no temp files left");
        assert!(rename_replace(&d.join("missing"), &b).is_err(), "a missing file fails at once");
        // A target still in use (as an exe whose process is exiting) is waited out...
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&b).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            drop(held);
        });
        std::fs::write(&a, b"newer").unwrap();
        rename_replace(&a, &b).unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"newer");
        // ...but not forever.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&b).unwrap();
        std::fs::write(&a, b"x").unwrap();
        assert!(rename_within(&a, &b, std::time::Duration::from_millis(300)).is_err());
        drop(held);
        std::fs::remove_file(&a).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }
}
