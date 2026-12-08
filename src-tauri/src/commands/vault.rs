//! Vault, master password and recovery-code commands.

use super::*;

// ---------- vault ----------

// The lists the UI reads on every refresh are async (here and below): a sync command runs on the main
// thread, and one waiting on the DB lock (a backup, a tracker write) would freeze the window.
#[tauri::command(async)]
pub fn vault_status(s: State<'_, App>) -> Result<VaultStatus> {
    Ok(VaultStatus {
        mode: s.vault.mode(),
        locked: s.vault.is_locked(),
        accounts: s.db.accounts()?.len() as u32,
        auto_lock_minutes: s.db.settings()?.auto_lock_minutes,
        has_recovery: s.db.recovery_record()?.is_some(),
    })
}

#[tauri::command]
pub async fn vault_unlock(app: AppHandle, s: State<'_, App>, password: String) -> Result<()> {
    let rec = s.db.vault_record()?.ok_or(AppError::Internal("vault record missing".into()))?;
    s.vault.unlock(&rec, &password)?;
    after_unlock(&app, &s);
    Ok(())
}

fn after_unlock(app: &AppHandle, s: &App) {
    let later = std::mem::take(&mut *s.rotated_later.lock().unwrap_or_else(|e| e.into_inner()));
    later.into_iter().for_each(|(id, cookie)| s.store_rotated(id, cookie));
    crate::tray::refresh(app);
}

/// Forgot the password: `code` sets `new_password` and unlocks. The code is used up; returns the
/// fresh one, which the UI shows once. A vault without a code answers like a wrong code.
#[tauri::command]
pub async fn vault_recover(app: AppHandle, s: State<'_, App>, code: String, new_password: String) -> Result<String> {
    let recovery = s.db.recovery_record()?.ok_or(AppError::WrongPassword)?;
    let (rec, new_code, new_recovery) = crate::vault::recover(&recovery, &code, &new_password)?;
    s.db.save_vault_and_recovery(&rec, &new_recovery)?;
    s.vault.unlock(&rec, &new_password)?;
    after_unlock(&app, &s);
    Ok(new_code.expose().to_owned())
}

/// A new recovery code, shown once by the UI. Replaces (revokes) the one before.
#[tauri::command]
pub async fn vault_recovery_create(s: State<'_, App>, current_password: String) -> Result<String> {
    let rec = s.db.vault_record()?.ok_or(AppError::Internal("vault record missing".into()))?;
    if rec.mode != VaultMode::Master {
        return Err(AppError::Invalid(tr!("No master password is set.")));
    }
    s.vault.check_password(&rec, &current_password)?;
    let (code, recovery) = s.vault.seal_recovery()?;
    s.db.save_recovery_record(&recovery)?;
    Ok(code.expose().to_owned())
}

/// What a saved code file says. Refuses anything but a code, so the command that writes it can't
/// be used to put other content in a file.
pub(super) fn recovery_file_text(code: &str) -> Result<String> {
    let code = crate::vault::master::normalize_code(code).ok_or_else(not_a_code)?;
    Ok(tr!(
        "AltHarbor recovery code: {code}\n\nIf you forget your master password, press Forgot password? on the unlock screen and enter this code. \
         It works once, for this Windows user on this PC.\n\nAnyone who finds this file on this PC can open your vault. Keep it on a USB stick, \
         a phone or paper.\n",
        code = code.expose()
    ))
}

fn not_a_code() -> AppError {
    AppError::Invalid(tr!("That isn't a recovery code."))
}

#[tauri::command]
pub async fn vault_recovery_save(path: String, code: String) -> Result<()> {
    crate::vault::backup::write_atomic(Path::new(&path), recovery_file_text(&code)?.as_bytes())
}

/// Copies a code as `account_copy_cookie` does a cookie: not into Windows clipboard history, and
/// cleared again.
#[tauri::command]
pub async fn vault_recovery_copy(app: AppHandle, s: State<'_, App>, code: String) -> Result<()> {
    let code = crate::vault::master::normalize_code(&code).ok_or_else(not_a_code)?;
    copy_secret(&app, &s, code)
}

/// Returns once locked: the UI shows the lock screen then, and an unlock can't come in between.
#[tauri::command]
pub async fn vault_lock(app: AppHandle) -> Result<()> {
    if app.state::<App>().vault.mode() == VaultMode::Master {
        tauri::async_runtime::spawn_blocking(move || lock_vault_now(&app)).await.map_err(|e| AppError::Internal(e.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn vault_set_mode(
    app: AppHandle,
    s: State<'_, App>,
    mode: VaultMode,
    current_password: Option<String>,
    new_password: Option<String>,
) -> Result<()> {
    let rec = s.db.vault_record()?.ok_or(AppError::Internal("vault record missing".into()))?;
    // Otherwise setting a master password would be a way round the Hello check on reveal.
    if rec.mode == VaultMode::Dpapi && mode == VaultMode::Master && crate::vault::hello_available().await {
        reauth(&app, &s, None, &tr!("Confirm it's you to set a master password.")).await?;
    }
    let new_rec = s.vault.rewrap(&rec, mode, current_password.as_deref(), new_password.as_deref())?;
    s.db.save_vault_record(&new_rec)?;
    s.vault.set_mode(mode);
    crate::tray::refresh(&app);
    Ok(())
}

/// Called by the UI (throttled) on user input; drives auto-lock.
#[tauri::command]
pub fn app_activity(s: State<'_, App>) {
    s.vault.touch();
}
