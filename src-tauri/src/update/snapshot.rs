//! The database's pre-update snapshot and its restore.
//!
//! - Taken with SQLite's Online Backup API from the app's own open connection (one `step(-1)`,
//!   one read transaction, so committed pages still in the WAL are included), into a new file
//!   keyed with the same SQLCipher key. Never a copy of `roalt.db` itself.
//! - Checked before it counts: `integrity_check`, `cipher_integrity_check`, and each table's row
//!   count plus `user_version` equal to the source. Only then renamed (write-through) into place.
//! - Restored only from a snapshot that passes the same check, through a flushed copy renamed
//!   over the database (its `-wal` / `-shm` removed first), and checked again after.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use rusqlite::backup::{Backup, StepResult};

use super::fsx::{copy_flushed, remove_if_exists, rename_replace};
use crate::error::{AppError, Result};
use crate::storage::cipher;

pub type Fingerprint = Vec<(String, i64)>;

fn beside(p: &Path, suffix: &str) -> PathBuf {
    cipher::beside(p, suffix)
}

fn failed(why: &str) -> AppError {
    log::error!("update snapshot: {why}");
    AppError::Storage(format!("the database snapshot failed: {why}"))
}

/// Opens `path` with `key` and checks it: SQLite's and SQLCipher's integrity checks, then the
/// fingerprint (every table's row count and `user_version`).
pub fn check(path: &Path, key: &[u8]) -> Result<Fingerprint> {
    // Never created here: a missing file is an error, not a new empty database.
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_URI | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    cipher::unlock(&conn, key)?;
    let ok: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if ok != "ok" {
        return Err(failed("integrity check"));
    }
    let cipher_errors = conn.prepare("PRAGMA cipher_integrity_check")?.query_map([], |r| r.get::<_, String>(0))?.count();
    if cipher_errors != 0 {
        return Err(failed("cipher integrity check"));
    }
    let fp = cipher::fingerprint(&conn)?;
    // An empty (say, truncated to nothing) file opens as a valid database with no schema.
    if fp.first().is_none_or(|(_, version)| *version == 0) {
        return Err(failed("no schema version"));
    }
    Ok(fp)
}

/// The snapshot of the database open on `src` (its file is `db_file`, whose key file is used)
/// into the new file `to`. The caller holds the only connection, so nothing writes meanwhile.
pub fn take(src: &Connection, db_file: &Path, to: &Path) -> Result<Fingerprint> {
    let key = cipher::read_key(db_file)?;
    let expected = cipher::fingerprint(src)?;
    let partial = beside(to, ".partial");
    remove_if_exists(&partial)?;
    let copied = (|| {
        {
            let mut dst = Connection::open(&partial)?;
            dst.execute_batch(&format!("PRAGMA key = {};", cipher::key_literal(&key).as_str()))
                .map_err(|_| AppError::Storage("setting the snapshot key failed".into()))?;
            let b = Backup::new(src, &mut dst)?;
            match b.step(-1)? {
                StepResult::Done => {}
                other => return Err(failed(&format!("backup stopped early ({other:?})"))),
            }
        }
        std::fs::File::options().read(true).write(true).open(&partial)?.sync_all()?;
        let got = check(&partial, &key)?;
        if got != expected {
            return Err(failed("the copy's row counts differ from the database"));
        }
        // `check` reopened it; nothing is left beside it once closed, but be sure.
        remove_if_exists(&beside(&partial, "-wal"))?;
        remove_if_exists(&beside(&partial, "-shm"))?;
        rename_replace(&partial, to)
    })();
    if copied.is_err() {
        let _ = remove_if_exists(&partial);
    }
    copied.map(|()| expected)
}

/// Puts the verified `snapshot` back as `db_file` (the app must not be running). The snapshot
/// itself is kept; the result is checked against it.
pub fn restore(snapshot: &Path, db_file: &Path) -> Result<Fingerprint> {
    let key = cipher::read_key(db_file)?;
    let want = check(snapshot, &key)?;
    let tmp = beside(db_file, ".restoring");
    copy_flushed(snapshot, &tmp)?;
    remove_if_exists(&beside(db_file, "-wal"))?;
    remove_if_exists(&beside(db_file, "-shm"))?;
    rename_replace(&tmp, db_file)?;
    let got = check(db_file, &key)?;
    if got != want {
        return Err(failed("the restored database differs from the snapshot"));
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Db;
    use crate::update::channel::tests::tempfile_dir;

    /// An encrypted WAL database with rows that are only in the WAL (never checkpointed).
    fn wal_db(dir: &Path) -> (Connection, PathBuf) {
        let file = dir.join("roalt.db");
        let key = cipher::new_key(&crate::storage::key_path(&file)).unwrap();
        let conn = Connection::open(&file).unwrap();
        cipher::unlock(&conn, &key).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(x); PRAGMA user_version = 7;").unwrap();
        for i in 0..200 {
            conn.execute("INSERT INTO t VALUES (?1)", [i]).unwrap();
        }
        (conn, file)
    }

    #[test]
    fn the_snapshot_includes_rows_still_in_the_wal() {
        let dir = tempfile_dir("snap-wal");
        let (conn, file) = wal_db(&dir);
        let wal = std::fs::metadata(beside(&file, "-wal")).map(|m| m.len()).unwrap_or(0);
        assert!(wal > 0, "the rows are in the WAL, not the main file");
        // Copying only roalt.db would miss them: the main file alone has no table yet.
        let naive = dir.join("naive.db");
        std::fs::copy(&file, &naive).unwrap();
        std::fs::copy(crate::storage::key_path(&file), crate::storage::key_path(&naive)).unwrap();
        let naive_rows = check(&naive, &cipher::read_key(&naive).unwrap()).ok().and_then(|fp| fp.into_iter().find(|(t, _)| t == "t"));
        assert!(naive_rows.is_none(), "a plain file copy misses the WAL's rows (why the backup API is used)");

        let snap = dir.join("roalt.db.pre-0.2.0");
        let fp = take(&conn, &file, &snap).unwrap();
        assert!(fp.contains(&("t".into(), 200)) && fp.contains(&("user_version".into(), 7)));
        assert!(!beside(&snap, ".partial").exists());
        let key = cipher::read_key(&file).unwrap();
        assert_eq!(check(&snap, &key).unwrap(), fp);
        // It is encrypted: no SQLite header, and it doesn't open without the key.
        assert_ne!(&std::fs::read(&snap).unwrap()[..15], b"SQLite format 3");
        assert!(check(&snap, &[0u8; 32]).is_err());
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_puts_the_snapshot_back_and_checks_it() {
        let dir = tempfile_dir("snap-restore");
        let (conn, file) = wal_db(&dir);
        let snap = dir.join("roalt.db.pre-0.2.0");
        let fp = take(&conn, &file, &snap).unwrap();
        // The "new version" writes and migrates after the snapshot.
        conn.execute_batch("INSERT INTO t VALUES (999); CREATE TABLE new_feature(y); PRAGMA user_version = 8;").unwrap();
        drop(conn);
        assert_eq!(restore(&snap, &file).unwrap(), fp);
        let key = cipher::read_key(&file).unwrap();
        assert_eq!(check(&file, &key).unwrap(), fp, "the new rows and table are gone");
        assert!(snap.exists(), "the snapshot is kept");
        // A damaged snapshot is never restored over the database.
        let mut bytes = std::fs::read(&snap).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xff;
        let bad = dir.join("bad.snapshot");
        std::fs::write(&bad, &bytes).unwrap();
        let before = std::fs::read(&file).unwrap();
        assert!(restore(&bad, &file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), before, "the database is untouched");
        // What a rollback asks before restoring (stage 4): the good snapshot passes, these don't.
        use crate::update::swap::{Fs, RealFs};
        assert!(RealFs.snapshot_ok(&snap, &file));
        assert!(!RealFs.snapshot_ok(&bad, &file), "damaged");
        std::fs::write(&bad, b"").unwrap();
        assert!(!RealFs.snapshot_ok(&bad, &file), "empty");
        assert!(!RealFs.snapshot_ok(&dir.join("missing.snapshot"), &file), "missing");
        assert!(!dir.join("missing.snapshot").exists(), "checking never creates the file");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Why a rollback restores the database: an older build refuses one a newer build migrated.
    #[test]
    fn an_older_build_refuses_a_migrated_database_until_the_snapshot_is_restored() {
        let dir = tempfile_dir("snap-old-build");
        let file = dir.join("roalt.db");
        let db = Db::open(&file).unwrap();
        let schema = db.schema().unwrap();
        let snap = dir.join("roalt.db.pre-next");
        let (guard, fp) = db.snapshot_and_hold(&snap).unwrap();
        assert!(fp.contains(&("user_version".into(), schema)));
        // The newer build migrates one step further.
        guard.execute_batch(&format!("CREATE TABLE from_the_future(z); PRAGMA user_version = {};", schema + 1)).unwrap();
        drop(guard);
        drop(db);
        assert!(Db::open(&file).is_err(), "this build refuses a database from a newer one");
        restore(&snap, &file).unwrap();
        let db = Db::open(&file).expect("opens again after the restore");
        assert_eq!(db.schema().unwrap(), schema);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
