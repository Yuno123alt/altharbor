//! Vault and recovery records.

use super::*;

impl Db {
    pub fn vault_record(&self) -> Result<Option<VaultRecord>> {
        let sql = "SELECT mode, wrapped_key, kdf_salt, kdf_m_kib, kdf_t, kdf_p FROM vault WHERE id = 1";
        let rec = self
            .conn()
            .query_row(sql, [], |r| {
                let mode = match r.get::<_, String>(0)?.as_str() {
                    "master" => VaultMode::Master,
                    "dpapi" => VaultMode::Dpapi,
                    other => {
                        log::warn!("unknown vault mode {other:?}; treating it as dpapi");
                        VaultMode::Dpapi
                    }
                };
                let kdf = match (r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?) {
                    (Some(salt), Some(m_kib), Some(t), Some(p)) => Some(Kdf { salt, m_kib, t, p }),
                    _ => None,
                };
                Ok(VaultRecord { mode, wrapped_key: r.get(1)?, kdf })
            })
            .optional()?;
        Ok(rec)
    }

    pub fn save_vault_record(&self, rec: &VaultRecord) -> Result<()> {
        self.save_vault(rec, None)
    }

    /// Both or neither: a recovery is only done, and its old code void, with the new password.
    pub fn save_vault_and_recovery(&self, rec: &VaultRecord, recovery: &RecoveryRecord) -> Result<()> {
        self.save_vault(rec, Some(recovery))
    }

    fn save_vault(&self, rec: &VaultRecord, recovery: Option<&RecoveryRecord>) -> Result<()> {
        let (mode, kdf) = match rec.mode {
            VaultMode::Dpapi => ("dpapi", None),
            VaultMode::Master => ("master", rec.kdf.as_ref()),
        };
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO vault (id, mode, wrapped_key, kdf_salt, kdf_m_kib, kdf_t, kdf_p) \
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![mode, rec.wrapped_key, kdf.map(|k| &k.salt), kdf.map(|k| k.m_kib), kdf.map(|k| k.t), kdf.map(|k| k.p)],
        )?;
        // A recovery code belongs to the master password: it goes when that does.
        if rec.mode == VaultMode::Dpapi {
            tx.execute("DELETE FROM vault_recovery", [])?;
        }
        if let Some(r) = recovery {
            write_recovery(&tx, r)?;
        }
        tx.commit()?;
        flush_old_wraps(&c)
    }

    pub fn recovery_record(&self) -> Result<Option<RecoveryRecord>> {
        let sql = "SELECT wrapped_key, kdf_salt, kdf_m_kib, kdf_t, kdf_p FROM vault_recovery WHERE id = 1";
        let rec = self
            .conn()
            .query_row(sql, [], |r| {
                Ok(RecoveryRecord { wrapped_key: r.get(0)?, kdf: Kdf { salt: r.get(1)?, m_kib: r.get(2)?, t: r.get(3)?, p: r.get(4)? } })
            })
            .optional()?;
        Ok(rec)
    }

    /// Replaces the record, which revokes the old code.
    pub fn save_recovery_record(&self, recovery: &RecoveryRecord) -> Result<()> {
        let c = self.conn();
        write_recovery(&c, recovery)?;
        flush_old_wraps(&c)
    }
}
