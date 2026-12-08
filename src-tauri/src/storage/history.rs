//! Servers, playtime, crashes, the cache and tracked clients.

use super::*;

impl Db {
    /// Records a server the account's client reached, unless it was already the latest; only its
    /// newest `MAX_SERVERS` are kept.
    pub fn add_server(&self, account_id: i64, v: &ServerVisit) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let latest: Option<String> = tx
            .query_row("SELECT job_id FROM server_history WHERE account_id = ?1 ORDER BY id DESC LIMIT 1", [account_id], |r| r.get(0))
            .optional()?;
        if latest.as_deref() != Some(&v.job_id) {
            tx.execute(
                "INSERT INTO server_history (account_id, place_id, job_id, private, joined_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![account_id, v.place_id, v.job_id, v.private, v.joined_at],
            )?;
            tx.execute(
                "DELETE FROM server_history WHERE account_id = ?1 AND id NOT IN \
                 (SELECT id FROM server_history WHERE account_id = ?1 ORDER BY id DESC LIMIT ?2)",
                params![account_id, MAX_SERVERS],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The account's servers, newest first.
    pub fn servers(&self, account_id: i64) -> Result<Vec<ServerVisit>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT place_id, job_id, private, joined_at FROM server_history WHERE account_id = ?1 ORDER BY id DESC")?;
        let rows = st.query_map([account_id], |r| Ok(ServerVisit { place_id: r.get(0)?, job_id: r.get(1)?, private: r.get(2)?, joined_at: r.get(3)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds time in a game, as (account id, place id, ms) from `Tracker::take_playtime`, played up
    /// to `at` (Unix ms). An account removed meanwhile is skipped.
    pub fn add_playtime(&self, rows: &[(i64, i64, i64)], at: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for (account_id, place_id, ms) in rows {
            tx.execute(
                "INSERT INTO playtime (account_id, place_id, ms, last_played) \
                 SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = ?1) \
                 ON CONFLICT (account_id, place_id) DO UPDATE SET ms = ms + excluded.ms, last_played = MAX(last_played, excluded.last_played)",
                params![account_id, place_id, ms, at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every account's time in each place, the most played first.
    pub fn playtime(&self) -> Result<Vec<PlaytimeRow>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT account_id, place_id, ms, last_played FROM playtime ORDER BY ms DESC")?;
        let rows = st.query_map([], |r| Ok(PlaytimeRow { account_id: r.get(0)?, place_id: r.get(1)?, ms: r.get(2)?, last_played: r.get(3)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records a client that ended badly; only the newest 200 are kept.
    pub fn add_crash(&self, c: &NewCrash) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO crashes (instance_id, account_id, kind, at, uptime_ms, reason, place_id, log_path) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![c.instance_id, c.account_id, c.kind.as_str(), c.at, c.uptime_ms, c.reason, c.place_id, c.log_path],
        )?;
        tx.execute("DELETE FROM crashes WHERE id NOT IN (SELECT id FROM crashes ORDER BY id DESC LIMIT ?1)", [MAX_CRASHES])?;
        tx.commit()?;
        Ok(())
    }

    /// Newest first.
    pub fn crashes(&self) -> Result<Vec<Crash>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT id, instance_id, account_id, kind, at, uptime_ms, reason, place_id, log_path IS NOT NULL \
             FROM crashes ORDER BY id DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Crash {
                id: r.get(0)?,
                instance_id: r.get(1)?,
                account_id: r.get(2)?,
                kind: {
                    let s: String = r.get(3)?;
                    let kind = CrashKind::parse(&s);
                    if kind.as_str() != s {
                        log::debug!("unknown crash kind {s:?}");
                    }
                    kind
                },
                at: r.get(4)?,
                uptime_ms: r.get(5)?,
                reason: r.get(6)?,
                place_id: r.get(7)?,
                has_log: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The client log of a recorded crash (`NotFound` when there is none).
    pub fn crash_log(&self, id: i64) -> Result<String> {
        let path: Option<String> = self.conn().query_row("SELECT log_path FROM crashes WHERE id = ?1", [id], |r| r.get(0))?;
        path.ok_or(AppError::NotFound)
    }

    /// A cached API answer no older than `max_age_ms`, with when it was fetched (unix ms).
    pub fn cache_get(&self, key: &str, max_age_ms: i64, now: i64) -> Result<Option<(String, i64)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT value, fetched_at FROM cache WHERE key = ?1 AND fetched_at >= ?2",
                params![key, now - max_age_ms],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn cache_put(&self, key: &str, value: &str, fetched_at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO cache (key, value, fetched_at) VALUES (?1, ?2, ?3)",
            params![key, value, fetched_at],
        )?;
        Ok(())
    }

    /// Replaces the saved tracked clients with `rows` (instance id, JSON).
    pub fn save_tracked(&self, rows: &[(String, String)]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM tracked", [])?;
        for (id, data) in rows {
            tx.execute("INSERT INTO tracked (instance_id, data) VALUES (?1, ?2)", params![id, data])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The saved tracked clients (JSON each).
    pub fn tracked(&self) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT data FROM tracked")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
