//! SQLite storage. One connection behind a mutex; every query is short. A database file is
//! encrypted whole (`cipher`).
// ponytail: queries run on the calling (tokio) thread; move to spawn_blocking if any grows slow.

pub(crate) mod cipher;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use rusqlite_migration::{M, Migrations};

use crate::commands::now_ms;
use crate::error::{AppError, Result};
use crate::model::{AccountBan, AccountPatch, AccountStatus, AccountSummary, Crash, CrashKind, Group, GroupInput, PlaytimeRow, ServerVisit, Settings, VaultMode};
use crate::vault::{Kdf, RecoveryRecord, VaultRecord};

mod accounts;
mod history;
mod settings;
mod vault;
#[cfg(test)]
mod tests;

/// What `upsert_account` writes. `cookie` is the encrypted blob.
pub struct NewAccount<'a> {
    pub user_id: i64,
    pub username: &'a str,
    pub display_name: &'a str,
    pub cookie: &'a [u8],
    pub status: AccountStatus,
    pub checked_at: Option<i64>,
}

/// One checked backup account, ready to write (`Db::import_backup`).
pub struct ImportAccount {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    /// Encrypted.
    pub cookie: Vec<u8>,
    /// The account was stored at the check and this cookie was proven to sign in as it: it may
    /// replace the stored one. False: written only if the account still isn't stored.
    pub replaces: bool,
    pub meta: AccountMeta,
    /// Encrypted.
    pub password: Option<Vec<u8>>,
    pub groups: Vec<String>,
    pub patch: Option<AccountPatch>,
    pub main: bool,
}

/// A backup favourite with its target encrypted.
pub struct ImportFavourite {
    pub name: String,
    pub target: Vec<u8>,
    pub user_ids: Vec<i64>,
    pub in_tray: bool,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct ImportCounts {
    pub added: u32,
    pub updated: u32,
    /// Stored since the check, without a proven cookie.
    pub skipped: u32,
}

/// User-editable details, set wholesale by a backup import.
pub struct AccountMeta {
    pub alias: String,
    pub notes: String,
    pub color: Option<String>,
    pub favourite: bool,
}

pub struct Db {
    conn: Mutex<Connection>,
    /// The database file (its key is `cipher::read_key(file)`); None in memory.
    file: Option<PathBuf>,
}

/// The key file beside a database: `roalt.db` → `roalt.db.key`.
pub fn key_path(db: &Path) -> PathBuf {
    cipher::beside(db, ".key")
}

/// A `favourites` row; `target` is the encrypted `LaunchTarget` JSON (link codes are bearer secrets).
pub struct FavouriteRow {
    pub id: i64,
    pub name: String,
    pub target: Vec<u8>,
    pub account_ids: Vec<i64>,
    pub in_tray: bool,
    pub sort_order: i64,
    pub last_used_at: Option<i64>,
}

/// Set once `Db::public_guard_off_once` has run.
const PUBLIC_GUARD_OFF_ONCE: &str = "public_guard_default_v2";
/// Set once `Db::background_cover_once` has run.
const BACKGROUND_COVER_ONCE: &str = "background_cover_v2";
/// Set once `auto_install` has been decided for this profile (`auto_install_once`).
const AUTO_INSTALL_ONCE: &str = "auto_install_v1";
const MAX_ALIAS: usize = 64;
const MAX_NOTES: usize = 2000;
pub const MAX_GROUP_NAME: usize = 40;
/// Longest favourite name.
pub const MAX_FAVOURITE_NAME: usize = 60;
const MAX_CRASHES: i64 = 200;
const MAX_SERVERS: i64 = 50;

/// What `add_crash` writes: one client that ended badly. `log_path` never reaches the UI.
pub struct NewCrash<'a> {
    pub instance_id: &'a str,
    pub account_id: i64,
    pub kind: CrashKind,
    pub at: i64,
    pub uptime_ms: i64,
    pub reason: Option<&'a str>,
    pub place_id: Option<i64>,
    pub log_path: Option<&'a str>,
}

const ACCOUNT_SELECT: &str = "SELECT a.id, a.user_id, a.username, a.display_name, a.alias, a.notes, a.color, \
     a.favourite, a.sort_order, \
     (SELECT group_concat(ag.group_id ORDER BY g.sort_order, g.id) \
        FROM account_groups ag JOIN groups g ON g.id = ag.group_id WHERE ag.account_id = a.id), \
     a.status, a.status_checked_at, a.created_at, a.allow_disconnect, a.launch_args, a.discord_muted, a.fps_cap, a.full_quality, a.is_main, \
     a.custom_flags, a.pinned, a.ban_reason, a.ban_end, COALESCE(a.cookie_at, a.created_at) \
     FROM accounts a";

const GROUP_SELECT: &str = "SELECT id, name, color, sort_order FROM groups";

impl Db {
    /// Opens (creating if needed) and migrates. Encrypted (`cipher`: a new database gets a new
    /// key, a plain one from before is encrypted first), WAL, foreign keys on.
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        cipher::resume(path)?;
        let key = if key_path(path).exists() {
            cipher::read_key(path)?
        } else if path.exists() {
            cipher::migrate(path)?
        } else {
            cipher::new_key(&key_path(path))?
        };
        let conn = Connection::open(path)?;
        cipher::unlock(&conn, &key)?;
        drop(key);
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        Db::init(conn, Some(path.to_owned()))
    }

    pub fn open_in_memory() -> Result<Db> {
        Db::init(Connection::open_in_memory()?, None)
    }

    fn init(mut conn: Connection, file: Option<PathBuf>) -> Result<Db> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // secure_delete: freed pages (removed cookies, old key wraps) are zeroed, not left behind.
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
        // Migrations set user_version: 0 means this profile is being created now.
        let fresh = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 0;
        migrations()
            .to_latest(&mut conn)
            .map_err(|e| {
                log::error!("database migration failed: {e}");
                AppError::Storage(e.to_string())
            })?;
        let db = Db { conn: Mutex::new(conn), file };
        db.public_guard_off_once()?;
        db.background_cover_once()?;
        db.auto_install_once(fresh)?;
        Ok(db)
    }

    /// Automatic installation is on by default only for profiles created with it. A profile from
    /// before keeps what it chose: checking only (or not at all), never installing by itself.
    fn auto_install_once(&self, fresh: bool) -> Result<()> {
        if self.setting_value(AUTO_INSTALL_ONCE)?.is_some() {
            return Ok(());
        }
        if fresh {
            // New profiles check for updates and install them on quit; the defaults (also what
            // unreadable settings fall back to) keep both off.
            self.save_settings(&Settings { self_update: true, auto_install: true, ..Settings::default() })?;
        } else {
            let mut s = match self.setting_value("settings")? {
                None => Settings::default(),
                Some(j) => match serde_json::from_str::<Settings>(&j) {
                    Ok(s) => s,
                    // Corrupt settings are left for `settings` to report; decided on a later start.
                    Err(_) => return Ok(()),
                },
            };
            s.auto_install = false;
            self.save_settings(&s)?;
        }
        self.set_setting_value(AUTO_INSTALL_ONCE, Some("1"))
    }

    /// The public-network guard is off by default now. A stored "guard on" can't be told apart
    /// from the old default nobody chose, so it goes off once for everyone; choices made after
    /// that stay. Corrupt settings are left for `settings` to report.
    fn public_guard_off_once(&self) -> Result<()> {
        if self.setting_value(PUBLIC_GUARD_OFF_ONCE)?.is_some() {
            return Ok(());
        }
        if let Some(mut s) = self.setting_value("settings")?.and_then(|j| serde_json::from_str::<Settings>(&j).ok())
            && !s.allow_public_networks
        {
            s.allow_public_networks = true;
            self.save_settings(&s)?;
        }
        self.set_setting_value(PUBLIC_GUARD_OFF_ONCE, Some("1"))
    }

    /// The theme used to cover a background image by 70 to 90 %, which hid most pictures. A stored
    /// value over today's default goes down to it once; choices made after that stay.
    fn background_cover_once(&self) -> Result<()> {
        if self.setting_value(BACKGROUND_COVER_ONCE)?.is_some() {
            return Ok(());
        }
        let cover = Settings::default().background_dim;
        if let Some(mut s) = self.setting_value("settings")?.and_then(|j| serde_json::from_str::<Settings>(&j).ok())
            && s.background_dim > cover
        {
            s.background_dim = cover;
            self.save_settings(&s)?;
        }
        self.set_setting_value(BACKGROUND_COVER_ONCE, Some("1"))
    }

    /// A consistent copy of the open database, written to `path` (compacted: no freed pages
    /// come along) and encrypted with the same key, which goes beside it (`key_path`); then
    /// `then` with the database still locked, so nothing is written to it after the copy
    /// meanwhile. Fails when `path` exists.
    pub fn copy_to<T>(&self, path: &Path, then: impl FnOnce() -> Result<T>) -> Result<T> {
        if path.exists() {
            return Err(AppError::Invalid(tr!("That folder already has a AltHarbor database.")));
        }
        let conn = self.conn();
        match &self.file {
            Some(file) => {
                let key = cipher::read_key(file)?;
                // Under its final name only when whole: a kill here must not leave a folder
                // that looks as if it already had a database.
                let partial = path.with_extension("db.partial");
                let _ = std::fs::remove_file(&partial);
                cipher::export(&conn, &partial, &key)?;
                cipher::write_key(&key_path(path), &key)?;
                std::fs::rename(&partial, path)?;
            }
            None => {
                let path = path.to_str().ok_or_else(|| AppError::Invalid(tr!("That folder's name can't be used.")))?;
                conn.execute("VACUUM INTO ?1", [path])?;
            }
        }
        let out = then();
        drop(conn);
        out
    }

    /// The update's consistent encrypted snapshot (`update::snapshot::take`, SQLite's backup API),
    /// taken under the connection lock, which is returned still held: nothing can write between
    /// the copy and AltHarbor quitting for the switch. Also returns the copy's fingerprint.
    pub fn snapshot_and_hold(&self, to: &Path) -> Result<(MutexGuard<'_, Connection>, crate::update::snapshot::Fingerprint)> {
        let file = self.file.as_ref().ok_or_else(|| AppError::Internal("no database file to snapshot".into()))?;
        let conn = self.conn();
        let fp = crate::update::snapshot::take(&conn, file, to)?;
        Ok((conn, fp))
    }

    /// End-to-end update tests: a migration one step past this build's.
    #[cfg(feature = "update-e2e")]
    pub fn e2e_bump_schema(&self) -> Result<()> {
        let c = self.conn();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        c.execute_batch(&format!("CREATE TABLE IF NOT EXISTS e2e_future(x); PRAGMA user_version = {};", v + 1))?;
        Ok(())
    }

    /// The schema version (`PRAGMA user_version`): the number of migrations applied.
    pub fn schema(&self) -> Result<i64> {
        Ok(self.conn().query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| {
            log::warn!("database lock was poisoned by an earlier panic; recovering");
            // Cleared so this is logged once, not on every query.
            self.conn.clear_poison();
            e.into_inner()
        })
    }

}

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("migrations/001_init.sql")),
        M::up(include_str!("migrations/002_account_options.sql")),
        M::up(include_str!("migrations/003_crashes.sql")),
        M::up(include_str!("migrations/004_discord_mute.sql")),
        M::up(include_str!("migrations/005_fps_cap.sql")),
        M::up(include_str!("migrations/006_tracked.sql")),
        M::up(include_str!("migrations/007_full_quality.sql")),
        M::up(include_str!("migrations/008_server_history.sql")),
        M::up(include_str!("migrations/009_vault_recovery.sql")),
        M::up(include_str!("migrations/010_main_account.sql")),
        M::up(include_str!("migrations/011_macros.sql")),
        M::up(include_str!("migrations/012_drop_macros.sql")),
        M::up(include_str!("migrations/013_custom_flags.sql")),
        M::up(include_str!("migrations/014_playtime.sql")),
        M::up(include_str!("migrations/015_account_passwords.sql")),
        M::up(include_str!("migrations/016_pinned.sql")),
        M::up(include_str!("migrations/017_ban_cookie_age.sql")),
    ])
}

fn write_recovery(c: &Connection, r: &RecoveryRecord) -> Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO vault_recovery (id, wrapped_key, kdf_salt, kdf_m_kib, kdf_t, kdf_p) \
         VALUES (1, ?1, ?2, ?3, ?4, ?5)",
        params![r.wrapped_key, r.kdf.salt, r.kdf.m_kib, r.kdf.t, r.kdf.p],
    )?;
    Ok(())
}

/// The previous wrap of the data key must not survive in the WAL: it would open the vault
/// without the new (or any) master password, or with a revoked code.
fn flush_old_wraps(c: &Connection) -> Result<()> {
    // Committed by now: a failure here must not be reported as a failed save. The next
    // checkpoint removes the old wrap.
    match c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0)) {
        Ok(0) => {}
        Ok(_) => log::warn!("database journal not flushed after a vault change: busy"),
        Err(e) => log::warn!("database journal not flushed after a vault change: {e}"),
    }
    Ok(())
}

fn account_row(r: &Row) -> rusqlite::Result<AccountSummary> {
    let groups: Option<String> = r.get(9)?;
    Ok(AccountSummary {
        id: r.get(0)?,
        user_id: r.get(1)?,
        username: r.get(2)?,
        display_name: r.get(3)?,
        alias: r.get(4)?,
        notes: r.get(5)?,
        color: r.get(6)?,
        favourite: r.get(7)?,
        sort_order: r.get(8)?,
        group_ids: groups.map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
        status: {
            let s: String = r.get(10)?;
            let status = AccountStatus::parse(&s);
            if status.as_str() != s {
                log::debug!("unknown account status {s:?}");
            }
            status
        },
        status_checked_at: r.get(11)?,
        created_at: r.get(12)?,
        allow_disconnect: r.get(13)?,
        launch_args: r.get(14)?,
        discord_muted: r.get(15)?,
        fps_cap: r.get(16)?,
        full_quality: r.get(17)?,
        main: r.get(18)?,
        pinned: r.get(20)?,
        ban: r.get::<_, Option<String>>(21)?.map(|reason| AccountBan { reason, ends_at: r.get(22).ok().flatten() }),
        cookie_at: r.get(23)?,
        custom_flags: {
            let json: Option<String> = r.get(19)?;
            json.and_then(|j| serde_json::from_str(&j).inspect_err(|e| log::warn!("account custom flags unreadable, none used: {e}")).ok()).unwrap_or_default()
        },
    })
}

fn group_row(r: &Row) -> rusqlite::Result<Group> {
    Ok(Group { id: r.get(0)?, name: r.get(1)?, color: r.get(2)?, sort_order: r.get(3)? })
}

/// Rows changed by a write → `NotFound` when none.
fn found(changed: usize) -> Result<()> {
    if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
}

/// One statement, so atomic on its own (`Db::upsert_account`), and usable inside a transaction.
fn upsert_on(c: &Connection, a: &NewAccount) -> Result<i64> {
    let sql = "INSERT INTO accounts \
         (id, user_id, username, display_name, cookie, status, status_checked_at, sort_order, created_at, updated_at) \
         VALUES (MAX((SELECT COALESCE(MAX(id), 0) FROM accounts), \
                     (SELECT COALESCE(CAST(MAX(value) AS INTEGER), 0) FROM settings WHERE key = 'last_account_id')) + 1, \
                 ?1, ?2, ?3, ?4, ?5, ?6, (SELECT COALESCE(MAX(sort_order) + 1, 0) FROM accounts), ?7, ?7) \
         ON CONFLICT (user_id) DO UPDATE SET username = excluded.username, \
         display_name = excluded.display_name, cookie = excluded.cookie, status = excluded.status, \
         status_checked_at = excluded.status_checked_at, updated_at = excluded.updated_at, \
         cookie_at = excluded.updated_at \
         RETURNING id";
    let p = params![a.user_id, a.username, a.display_name, a.cookie, a.status.as_str(), a.checked_at, now_ms()];
    Ok(c.query_row(sql, p, |r| r.get(0))?)
}

/// `Db::update_account` on a transaction the caller commits.
fn update_on(tx: &Connection, id: i64, patch: &AccountPatch) -> Result<()> {
    let sql = "SELECT alias, notes, color, favourite FROM accounts WHERE id = ?1";
    let mut m = tx.query_row(sql, [id], |r| {
        Ok(AccountMeta { alias: r.get(0)?, notes: r.get(1)?, color: r.get(2)?, favourite: r.get(3)? })
    })?;
    if let Some(v) = &patch.alias {
        m.alias = v.clone();
    }
    if let Some(v) = &patch.notes {
        m.notes = v.clone();
    }
    if let Some(v) = &patch.color {
        m.color = Some(v.clone());
    }
    if let Some(v) = patch.favourite {
        m.favourite = v;
    }
    write_meta(tx, id, &m)?;
    if let Some(ids) = &patch.group_ids {
        replace_groups(tx, id, ids)?;
    }
    if let Some(v) = patch.allow_disconnect {
        tx.execute("UPDATE accounts SET allow_disconnect = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = &patch.launch_args {
        let v = Some(v.trim()).filter(|v| !v.is_empty());
        tx.execute("UPDATE accounts SET launch_args = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.discord_muted {
        tx.execute("UPDATE accounts SET discord_muted = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.fps_cap {
        tx.execute("UPDATE accounts SET fps_cap = ?2 WHERE id = ?1", params![id, Some(v).filter(|&v| v != 0)])?;
    }
    if let Some(v) = patch.full_quality {
        tx.execute("UPDATE accounts SET full_quality = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = &patch.custom_flags {
        let json = if v.is_empty() { None } else { Some(serde_json::to_string(v).map_err(|e| AppError::Internal(e.to_string()))?) };
        tx.execute("UPDATE accounts SET custom_flags = ?2 WHERE id = ?1", params![id, json])?;
    }
    if let Some(v) = patch.pinned {
        tx.execute("UPDATE accounts SET pinned = ?2 WHERE id = ?1", params![id, v])?;
    }
    if let Some(v) = patch.main {
        // One MAIN: marking this one unmarks any other.
        if v {
            tx.execute("UPDATE accounts SET is_main = 0 WHERE id <> ?1 AND is_main = 1", [id])?;
        }
        tx.execute("UPDATE accounts SET is_main = ?2 WHERE id = ?1", params![id, v])?;
    }
    Ok(())
}

fn group_on(c: &Connection, name: &str, color: Option<&str>) -> Result<i64> {
    let sql = "SELECT id FROM groups WHERE name = ?1";
    match c.query_row(sql, [name.trim()], |r| r.get(0)).optional()? {
        Some(id) => Ok(id),
        None => write_group(c, None, name, color),
    }
}

/// Trimmed, 1..=`MAX_FAVOURITE_NAME` chars.
fn favourite_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_FAVOURITE_NAME {
        return Err(AppError::Invalid(tr!("Favourite names need 1 to 60 characters.")));
    }
    Ok(name)
}

/// A new favourite, last in order.
fn insert_favourite_on(c: &Connection, name: &str, target: &[u8], account_ids: &[i64], in_tray: bool) -> Result<i64> {
    let name = favourite_name(name)?;
    let ids = serde_json::to_string(account_ids).map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(c.query_row(
        "INSERT INTO favourites (name, target, account_ids, in_tray, sort_order) \
         VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(sort_order) + 1, 0) FROM favourites)) RETURNING id",
        params![name, target, ids, in_tray],
        |r| r.get(0),
    )?)
}

fn invalid(msg: impl Into<String>) -> AppError {
    AppError::Invalid(msg.into())
}

/// `None` / `""` → no colour; `#rrggbb` → lower-cased; anything else → `Invalid`.
fn color(c: Option<&str>) -> Result<Option<String>> {
    match c.map(str::trim) {
        None | Some("") => Ok(None),
        Some(c) if c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(c.to_ascii_lowercase()))
        }
        Some(_) => Err(invalid(tr!("Colour must look like #a1b2c3."))),
    }
}

/// One unreadable value (from a newer version, say) costs that value, not every setting.
fn readable_settings(json: &str) -> Option<Settings> {
    let stored: serde_json::Map<String, serde_json::Value> = serde_json::from_str(json).ok()?;
    let mut good = serde_json::to_value(Settings::default()).ok()?;
    for (k, v) in stored {
        let mut next = good.clone();
        next[&k] = v;
        if serde_json::from_value::<Settings>(next.clone()).is_ok() {
            good = next;
        } else {
            log::warn!("setting {k} unreadable: using its default");
        }
    }
    serde_json::from_value(good).ok()
}

/// The limits on what `write_meta` stores.
pub fn check_meta(m: &AccountMeta) -> Result<()> {
    if m.alias.trim().chars().count() > MAX_ALIAS {
        return Err(invalid(tr!("Alias can be at most {max} characters.", max = MAX_ALIAS)));
    }
    if m.notes.chars().count() > MAX_NOTES {
        return Err(invalid(tr!("Notes can be at most {max} characters.", max = MAX_NOTES)));
    }
    color(m.color.as_deref()).map(|_| ())
}

fn write_meta(c: &Connection, id: i64, m: &AccountMeta) -> Result<()> {
    check_meta(m)?;
    let alias = m.alias.trim();
    let color = color(m.color.as_deref())?;
    let sql = "UPDATE accounts SET alias = ?2, notes = ?3, color = ?4, favourite = ?5, updated_at = ?6 WHERE id = ?1";
    found(c.execute(sql, params![id, alias, m.notes, color, m.favourite, now_ms()])?)
}

/// Caller holds a transaction.
fn replace_groups(c: &Connection, account_id: i64, group_ids: &[i64]) -> Result<()> {
    c.execute("DELETE FROM account_groups WHERE account_id = ?1", [account_id])?;
    for &gid in group_ids {
        let exists: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM groups WHERE id = ?1)", [gid], |r| r.get(0))?;
        if !exists {
            return Err(invalid(tr!("That group no longer exists.")));
        }
        c.execute("INSERT OR IGNORE INTO account_groups (account_id, group_id) VALUES (?1, ?2)", [account_id, gid])?;
    }
    Ok(())
}

/// Validates, then inserts (`id: None`) or updates a group; returns its id.
fn write_group(c: &Connection, id: Option<i64>, name: &str, color_in: Option<&str>) -> Result<i64> {
    let name = name.trim();
    if !(1..=MAX_GROUP_NAME).contains(&name.chars().count()) {
        return Err(invalid(tr!("Group names need 1 to {max} characters.", max = MAX_GROUP_NAME)));
    }
    let color = color(color_in)?;
    // `name` is COLLATE NOCASE, so `=` compares case-insensitively.
    let sql = "SELECT EXISTS (SELECT 1 FROM groups WHERE name = ?1 AND id IS NOT ?2)";
    if c.query_row(sql, params![name, id], |r| r.get::<_, bool>(0))? {
        return Err(invalid(tr!("A group called \"{name}\" already exists.", name = name)));
    }
    match id {
        None => {
            let sql = "INSERT INTO groups (name, color, sort_order) \
                 VALUES (?1, ?2, (SELECT COALESCE(MAX(sort_order) + 1, 0) FROM groups)) RETURNING id";
            Ok(c.query_row(sql, params![name, color], |r| r.get(0))?)
        }
        Some(id) => {
            found(c.execute("UPDATE groups SET name = ?2, color = ?3 WHERE id = ?1", params![id, name, color])?)?;
            Ok(id)
        }
    }
}
