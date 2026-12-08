//! Accounts, their groups and backup import.

use super::*;

impl Db {
    /// Ordered by `sort_order`, then `id`.
    pub fn accounts(&self) -> Result<Vec<AccountSummary>> {
        let c = self.conn();
        // The MAIN account first, everywhere accounts are listed.
        let mut st = c.prepare(&format!("{ACCOUNT_SELECT} ORDER BY a.is_main DESC, a.pinned DESC, a.sort_order, a.id"))?;
        Ok(st.query_map([], account_row)?.collect::<rusqlite::Result<_>>()?)
    }

    /// `NotFound` if missing.
    pub fn account(&self, id: i64) -> Result<AccountSummary> {
        Ok(self.conn().query_row(&format!("{ACCOUNT_SELECT} WHERE a.id = ?1"), [id], account_row)?)
    }

    /// The accounts marked Full quality (read every poll: only their ids).
    pub fn full_quality_accounts(&self) -> Result<Vec<i64>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id FROM accounts WHERE full_quality = 1")?;
        Ok(st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn account_id_for_user(&self, user_id: i64) -> Result<Option<i64>> {
        let sql = "SELECT id FROM accounts WHERE user_id = ?1";
        Ok(self.conn().query_row(sql, [user_id], |r| r.get(0)).optional()?)
    }

    /// Inserts, or updates username / display name / cookie / status of the row with this
    /// `user_id` (keeping alias, notes, colour, favourite, groups, order). New rows go last.
    /// Returns the account id.
    pub fn upsert_account(&self, a: &NewAccount) -> Result<i64> {
        upsert_on(&self.conn(), a)
    }

    /// Inserts a new account with its encrypted password in one transaction. Never touches an
    /// existing row: `Ok(None)` when this user id is stored already (nothing written).
    pub fn insert_new_account(&self, a: &NewAccount, password: &[u8]) -> Result<Option<i64>> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let exists: Option<i64> = tx.query_row("SELECT id FROM accounts WHERE user_id = ?1", [a.user_id], |r| r.get(0)).optional()?;
        if exists.is_some() {
            return Ok(None);
        }
        let sql = "INSERT INTO accounts              (id, user_id, username, display_name, cookie, status, status_checked_at, sort_order, created_at, updated_at, password)              VALUES (MAX((SELECT COALESCE(MAX(id), 0) FROM accounts),                          (SELECT COALESCE(CAST(MAX(value) AS INTEGER), 0) FROM settings WHERE key = 'last_account_id')) + 1,                      ?1, ?2, ?3, ?4, ?5, ?6, (SELECT COALESCE(MAX(sort_order) + 1, 0) FROM accounts), ?7, ?7, ?8)              RETURNING id";
        let p = params![a.user_id, a.username, a.display_name, a.cookie, a.status.as_str(), a.checked_at, now_ms(), password];
        let id: i64 = tx.query_row(sql, p, |r| r.get(0))?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// `(user id, encrypted password)`; None when no password is stored.
    pub fn account_password(&self, id: i64) -> Result<Option<(i64, Vec<u8>)>> {
        let row: Option<(i64, Option<Vec<u8>>)> =
            self.conn().query_row("SELECT user_id, password FROM accounts WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        match row {
            None => Err(AppError::NotFound),
            Some((user_id, pw)) => Ok(pw.map(|b| (user_id, b))),
        }
    }

    /// Sets (Some) or clears (None) an account's encrypted password.
    pub fn set_account_password(&self, id: i64, password: Option<&[u8]>) -> Result<()> {
        let n = self.conn().execute("UPDATE accounts SET password = ?2, updated_at = ?3 WHERE id = ?1", params![id, password, now_ms()])?;
        if n == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    pub fn set_meta(&self, id: i64, meta: &AccountMeta) -> Result<()> {
        write_meta(&self.conn(), id, meta)
    }

    /// Applies a UI patch. `color` must be `#rrggbb` or `""` (clear); alias ≤ 64 chars,
    /// notes ≤ 2000 chars; `group_ids` must exist and replace the current set; `launch_args`
    /// blank clears the override, `fps_cap` 0 likewise (the caller validates the rest).
    /// Bad input → `AppError::Invalid`, unknown id → `NotFound`.
    pub fn update_account(&self, id: i64, patch: &AccountPatch) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        update_on(&tx, id, patch)?;
        tx.commit()?;
        Ok(())
    }

    /// `(user_id, encrypted cookie)`.
    pub fn account_cookie(&self, id: i64) -> Result<(i64, Vec<u8>)> {
        let sql = "SELECT user_id, cookie FROM accounts WHERE id = ?1";
        Ok(self.conn().query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    pub fn set_cookie(&self, id: i64, blob: &[u8]) -> Result<()> {
        let sql = "UPDATE accounts SET cookie = ?2, updated_at = ?3, cookie_at = ?3 WHERE id = ?1";
        found(self.conn().execute(sql, params![id, blob, now_ms()])?)
    }

    /// The ban Roblox reported for the account, or `None` once it has none.
    pub fn set_ban(&self, id: i64, ban: Option<&AccountBan>) -> Result<()> {
        let sql = "UPDATE accounts SET ban_reason = ?2, ban_end = ?3 WHERE id = ?1";
        found(self.conn().execute(sql, params![id, ban.map(|b| b.reason.as_str()), ban.and_then(|b| b.ends_at)])?)
    }

    /// Also refreshes username / display name when given.
    pub fn set_status(
        &self,
        id: i64,
        status: AccountStatus,
        checked_at: i64,
        username: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<()> {
        let sql = "UPDATE accounts SET status = ?2, status_checked_at = ?3, username = COALESCE(?4, username), \
             display_name = COALESCE(?5, display_name), updated_at = ?6 WHERE id = ?1";
        found(self.conn().execute(sql, params![id, status.as_str(), checked_at, username, display_name, now_ms()])?)
    }

    /// `ids` get sort_order 0..n in that order; accounts not listed keep their relative
    /// order after them. One transaction.
    pub fn reorder_accounts(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let current: Vec<i64> = tx
            .prepare("SELECT id FROM accounts ORDER BY sort_order, id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        // ponytail: O(n²) contains checks; fine for hundreds of accounts, use a HashSet past that.
        let mut order: Vec<i64> = Vec::with_capacity(current.len());
        for id in ids.iter().chain(&current) {
            if current.contains(id) && !order.contains(id) {
                order.push(*id);
            }
        }
        for (i, id) in order.iter().enumerate() {
            tx.execute("UPDATE accounts SET sort_order = ?1 WHERE id = ?2", params![i as i64, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_accounts(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        for id in ids {
            // Cached Roblox data (Robux, 2-step, presence, limiteds) goes with the account.
            tx.execute(
                "DELETE FROM cache WHERE key IN \
                 (SELECT 'info:' || user_id FROM accounts WHERE id = ?1 \
                  UNION ALL SELECT 'headshot:' || user_id FROM accounts WHERE id = ?1 \
                  UNION ALL SELECT 'value:' || user_id FROM accounts WHERE id = ?1)",
                [id],
            )?;
            // An id is never used again: a late cookie rotation, a running client or a favourite
            // must not reach whoever is added next.
            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('last_account_id', ?1) ON CONFLICT (key) \
                 DO UPDATE SET value = MAX(CAST(value AS INTEGER), ?1)",
                [id],
            )?;
            tx.execute("UPDATE favourites SET account_ids = (SELECT json_group_array(value) FROM json_each(account_ids) WHERE value <> ?1)", [id])?;
            tx.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn groups(&self) -> Result<Vec<Group>> {
        let c = self.conn();
        let mut st = c.prepare(&format!("{GROUP_SELECT} ORDER BY sort_order, id"))?;
        Ok(st.query_map([], group_row)?.collect::<rusqlite::Result<_>>()?)
    }

    /// Name trimmed, 1..=40 chars, unique (case-insensitive) → else `Invalid`.
    /// Colour `#rrggbb` or none.
    pub fn save_group(&self, g: &GroupInput) -> Result<Group> {
        let c = self.conn();
        let id = write_group(&c, g.id, &g.name, g.color.as_deref())?;
        Ok(c.query_row(&format!("{GROUP_SELECT} WHERE id = ?1"), [id], group_row)?)
    }

    pub fn remove_group(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM groups WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Existing group id for this name (case-insensitive), or a new group.
    pub fn group_by_name_or_create(&self, name: &str, color: Option<&str>) -> Result<i64> {
        group_on(&self.conn(), name, color)
    }

    /// Replaces the account's group set.
    pub fn set_account_groups(&self, account_id: i64, group_ids: &[i64]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        found(tx.execute("UPDATE accounts SET updated_at = ?2 WHERE id = ?1", [account_id, now_ms()])?)?;
        replace_groups(&tx, account_id, group_ids)?;
        tx.commit()?;
        Ok(())
    }

    /// Writes a checked backup in one transaction: all of it, or (on any error) none of it.
    /// Cookies and passwords come encrypted; nothing here talks to Roblox. An account stored
    /// since the check without a proven cookie (`replaces` false) is skipped, never overwritten.
    pub fn import_backup(&self, groups: &[(String, Option<String>)], accounts: &[ImportAccount], favourites: &[ImportFavourite]) -> Result<ImportCounts> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        for (name, color) in groups {
            group_on(&tx, name, color.as_deref())?;
        }
        let mut n = ImportCounts::default();
        for a in accounts {
            let existing: Option<i64> = tx.query_row("SELECT id FROM accounts WHERE user_id = ?1", [a.user_id], |r| r.get(0)).optional()?;
            if existing.is_some() && !a.replaces {
                n.skipped += 1;
                continue;
            }
            let new = NewAccount { user_id: a.user_id, username: &a.username, display_name: &a.display_name, cookie: &a.cookie, status: AccountStatus::Unknown, checked_at: None };
            let id = upsert_on(&tx, &new)?;
            write_meta(&tx, id, &a.meta)?;
            if let Some(pw) = &a.password {
                tx.execute("UPDATE accounts SET password = ?2 WHERE id = ?1", params![id, pw])?;
            }
            let gids = a.groups.iter().map(|g| group_on(&tx, g, None)).collect::<Result<Vec<_>>>()?;
            replace_groups(&tx, id, &gids)?;
            if let Some(p) = &a.patch {
                update_on(&tx, id, p)?;
            }
            // Only ever marks, and only on a PC without a MAIN: a backup never takes MAIN away from this PC's.
            let has_main: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM accounts WHERE is_main = 1)", [], |r| r.get(0))?;
            if a.main && !has_main {
                update_on(&tx, id, &AccountPatch { main: Some(true), ..Default::default() })?;
            }
            if existing.is_some() { n.updated += 1 } else { n.added += 1 }
        }
        // Favourites this PC doesn't have yet, by name.
        let mut have: Vec<String> = tx.prepare("SELECT name FROM favourites")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for f in favourites {
            // Also the ones this import just added: a name twice in one file is added once.
            if have.contains(&f.name) {
                continue;
            }
            have.push(f.name.clone());
            let mut ids = Vec::new();
            for u in &f.user_ids {
                if let Some(id) = tx.query_row("SELECT id FROM accounts WHERE user_id = ?1", [u], |r| r.get(0)).optional()? {
                    ids.push(id);
                }
            }
            insert_favourite_on(&tx, &f.name, &f.target, &ids, f.in_tray)?;
        }
        tx.commit()?;
        Ok(n)
    }
}
