//! Settings, stored values and favourites.

use super::*;

impl Db {
    /// Defaults when nothing is stored yet (key `settings`, JSON).
    pub fn settings(&self) -> Result<Settings> {
        let sql = "SELECT value FROM settings WHERE key = 'settings'";
        let json: Option<String> = self.conn().query_row(sql, [], |r| r.get(0)).optional()?;
        // The JSON may hold secrets (webhook URLs): only where it broke is logged.
        Ok(json
            .and_then(|j| {
                serde_json::from_str(&j)
                    .inspect_err(|e| {
                        log::error!("stored settings are corrupt ({:?} at {}:{}); keeping what can be read", e.classify(), e.line(), e.column())
                    })
                    .ok()
                    .or_else(|| readable_settings(&j))
            })
            .unwrap_or_default())
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        let json = serde_json::to_string(s).map_err(|e| AppError::Internal(e.to_string()))?;
        self.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('settings', ?1)", [json])?;
        Ok(())
    }

    /// A value kept beside the settings under its own key (not `settings`), e.g. a vault blob.
    pub fn setting_value(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    /// Sets (Some) or removes (None) a value kept beside the settings.
    pub fn set_setting_value(&self, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(v) => self.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![key, v])?,
            None => self.conn().execute("DELETE FROM settings WHERE key = ?1", [key])?,
        };
        Ok(())
    }

    /// Favourites in order:`(id, name, encrypted target, account ids, in tray, sort order, last used)`.
    pub fn favourites(&self) -> Result<Vec<FavouriteRow>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT id, name, target, account_ids, in_tray, sort_order, last_used_at FROM favourites ORDER BY sort_order, id",
        )?;
        let rows = st.query_map([], |r| {
            let (id, ids): (i64, String) = (r.get(0)?, r.get(3)?);
            Ok(FavouriteRow {
                id,
                name: r.get(1)?,
                target: r.get(2)?,
                account_ids: serde_json::from_str(&ids)
                    .inspect_err(|e| log::warn!("favourite {id}: corrupt account ids ({e}); using none"))
                    .unwrap_or_default(),
                in_tray: r.get(4)?,
                sort_order: r.get(5)?,
                last_used_at: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Insert (`id: None`, goes last) or update; the name is trimmed, 1..=60 chars.
    pub fn save_favourite(&self, id: Option<i64>, name: &str, target: &[u8], account_ids: &[i64], in_tray: bool) -> Result<i64> {
        let c = self.conn();
        let Some(id) = id else { return insert_favourite_on(&c, name, target, account_ids, in_tray) };
        let name = favourite_name(name)?;
        let ids = serde_json::to_string(account_ids).map_err(|e| AppError::Internal(e.to_string()))?;
        let n = c.execute(
            "UPDATE favourites SET name = ?2, target = ?3, account_ids = ?4, in_tray = ?5 WHERE id = ?1",
            params![id, name, target, ids, in_tray],
        )?;
        if n == 0 {
            return Err(AppError::NotFound);
        }
        Ok(id)
    }

    pub fn remove_favourite(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM favourites WHERE id = ?1", [id])?;
        Ok(())
    }

    /// `ids` get sort_order 0..n; others keep their order after them.
    pub fn reorder_favourites(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let rest: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM favourites ORDER BY sort_order, id")?;
            let all = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
            all.into_iter().filter(|id| !ids.contains(id)).collect()
        };
        for (i, id) in ids.iter().chain(rest.iter()).enumerate() {
            tx.execute("UPDATE favourites SET sort_order = ?2 WHERE id = ?1", params![id, i as i64])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn touch_favourite(&self, id: i64, at: i64) -> Result<()> {
        self.conn().execute("UPDATE favourites SET last_used_at = ?2 WHERE id = ?1", params![id, at])?;
        Ok(())
    }
}
