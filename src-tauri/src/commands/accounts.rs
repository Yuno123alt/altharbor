//! Accounts, their details and groups.

use super::*;

// ---------- accounts ----------

#[tauri::command(async)]
pub fn accounts_list(s: State<'_, App>) -> Result<Vec<AccountSummary>> {
    s.db.accounts()
}

/// Accepts a raw value, `.ROBLOSECURITY=value`, quoted or with a trailing `;`.
pub(super) fn normalize_cookie(raw: &str) -> Result<Secret> {
    let v = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let v = v.strip_prefix(".ROBLOSECURITY=").unwrap_or(v).trim_end_matches(';').trim();
    if v.is_empty() || v.len() > 8192 || !v.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(AppError::Invalid(tr!("That doesn't look like a .ROBLOSECURITY cookie.")));
    }
    Ok(Secret::new(v))
}

/// Validates a cookie that is not stored yet and saves it as a new or refreshed account.
async fn add_account(app: &AppHandle, s: &App, cookie: Secret) -> Result<AccountSummary> {
    let (user, rotated): (AuthenticatedUser, _) = s.api.authenticated_user(0, &cookie).await?;
    let cookie = rotated.unwrap_or(cookie);
    let blob = s.vault.encrypt(&cookie_aad(user.id), cookie.expose().as_bytes())?;
    let id = s.db.upsert_account(&NewAccount {
        user_id: user.id,
        username: &user.name,
        display_name: &user.display_name,
        cookie: &blob,
        status: AccountStatus::Valid,
        checked_at: Some(now_ms()),
    })?;
    accounts_changed(app);
    s.db.account(id)
}

#[tauri::command]
pub async fn account_add_cookie(app: AppHandle, s: State<'_, App>, cookie: String) -> Result<AccountSummary> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    add_account(&app, &s, normalize_cookie(&cookie)?).await
}

/// Signs in through Roblox's own page. `username` and `password` (a bulk import's `user:pass`
/// line, both or neither) are filled in for the user, who still presses Log In; never stored.
#[tauri::command]
pub async fn account_add_login(app: AppHandle, s: State<'_, App>, username: Option<String>, password: Option<String>) -> Result<AccountSummary> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let fill = match (username, password.map(Secret::new)) {
        (None, None) => None,
        (Some(username), Some(password)) => Some(login_fill(username, password)?),
        _ => return Err(AppError::Invalid(tr!("Give both a username and a password, or neither."))),
    };
    let cookie = webview::capture_login(&app, &s.data_dir, fill.as_ref()).await?;
    add_account(&app, &s, cookie).await
}

/// What a `user:pass` line may fill in: a username, email or phone (1-254 characters, no spaces)
/// and a password of 1-256 characters.
fn login_fill(username: String, password: Secret) -> Result<webview::LoginFill> {
    let name = username.trim();
    if name.is_empty() || name.chars().count() > 254 || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::Invalid(tr!("That isn't a Roblox username: use 1 to 254 characters without spaces.")));
    }
    let len = password.expose().chars().count();
    if len == 0 || len > 256 {
        return Err(AppError::Invalid(tr!("The password must be 1 to 256 characters.")));
    }
    Ok(webview::LoginFill { username: name.to_owned(), password })
}

/// Closes the open Roblox sign-in window (a bulk import's Stop); its sign-in ends cancelled.
#[tauri::command]
pub fn account_login_cancel(app: AppHandle) {
    webview::close_login(&app);
}

/// The start of every .ROBLOSECURITY value.
const COOKIE_MARK: &str = "_|WARNING:-DO-NOT-SHARE-THIS.";

/// Every .ROBLOSECURITY value in pasted text (pure), once each: on any line, from the warning
/// to the next space, quote, `;`, `,` or `:` after it, so `user:pass:cookie` lines and plain
/// lists both work.
pub(super) fn find_cookies(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some(at) = rest.find(COOKIE_MARK) {
            let tail = &rest[at..];
            // The warning ends with "|_"; the value proper starts after it.
            let body = tail.find("|_").map_or(COOKIE_MARK.len(), |i| i + 2);
            let end = tail[body..].find(|c: char| !c.is_ascii_graphic() || "\"';,:".contains(c)).map_or(tail.len(), |i| body + i);
            let c = &tail[..end];
            if end > body && !out.iter().any(|o| o == c) {
                out.push(c.to_owned());
            }
            rest = &tail[end..];
        }
    }
    out
}

/// Adds each cookie in turn through the single-account path (checked with Roblox, a short
/// pause between them). A cookie for an account already stored refreshes it (`updated`); the
/// same cookie twice counts once.
async fn import_cookies(app: &AppHandle, s: &App, cookies: Vec<(Secret, ImportExtras)>) -> Result<ImportReport> {
    let mut report = ImportReport::default();
    let before: Vec<i64> = s.db.accounts()?.iter().map(|a| a.id).collect();
    for (i, (cookie, extras)) in cookies.into_iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        match add_account(app, s, cookie).await {
            Ok(a) => {
                if before.contains(&a.id) { report.updated += 1 } else { report.added += 1 }
                let patch = AccountPatch {
                    alias: Some(extras.alias.chars().take(64).collect()).filter(|v: &String| !v.trim().is_empty()),
                    notes: Some(extras.notes.chars().take(2000).collect()).filter(|v: &String| !v.trim().is_empty()),
                    ..Default::default()
                };
                if (patch.alias.is_some() || patch.notes.is_some()) && let Err(e) = s.db.update_account(a.id, &patch) {
                    log::warn!("import: details of account {} not kept: {e}", a.id);
                }
            }
            Err(AppError::Locked) => return Err(AppError::Locked),
            Err(e) => {
                log::info!("import: a cookie was refused: {e}");
                report.failed += 1;
            }
        }
    }
    accounts_changed(app);
    Ok(report)
}

/// What an import keeps besides the cookie.
#[derive(Default)]
pub(super) struct ImportExtras {
    pub(super) alias: String,
    pub(super) notes: String,
}

/// Every cookie found in pasted text (`find_cookies`), added one by one. `skipped`: repeats.
#[tauri::command]
pub async fn accounts_import_cookies(app: AppHandle, s: State<'_, App>, text: String) -> Result<ImportReport> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let found = find_cookies(&text);
    if found.is_empty() {
        return Err(AppError::Invalid(tr!("No .ROBLOSECURITY cookies found. Each starts with _|WARNING:-DO-NOT-SHARE-THIS.")));
    }
    let total = text.matches(COOKIE_MARK).count();
    let cookies = found.iter().map(|c| normalize_cookie(c).map(|c| (c, ImportExtras::default()))).collect::<Result<Vec<_>>>()?;
    let mut report = import_cookies(&app, &s, cookies).await?;
    report.skipped = total.saturating_sub(found.len()) as u32;
    Ok(report)
}

/// Roblox Account Manager's DPAPI entropy (ic3w0lf22/Roblox-Account-Manager, AccountManager.cs).
const RAM_ENTROPY: &[u8] = b"ROBLOX ACCOUNT MANAGER | :) | BROUGHT TO YOU BUY ic3w0lf";
/// Starts a RAM file saved with its own password (libsodium; not readable here).
const RAM_HEADER: &[u8] = b"Roblox Account Manager created by ic3w0lf22 @ github.com .......";

/// One account of RAM's AccountData.json.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RamAccount {
    #[serde(default)]
    security_token: Option<String>,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

/// RAM's accounts from its saved JSON (pure): the cookie (blank: None), alias and description.
pub(super) fn ram_accounts(json: &[u8]) -> Result<Vec<(Option<String>, ImportExtras)>> {
    let list: Vec<RamAccount> = serde_json::from_slice(json.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(json))
        .map_err(|e| {
            log::debug!("RAM AccountData.json unreadable: {:?} at {}:{}", e.classify(), e.line(), e.column());
            AppError::Invalid(tr!("That isn't a Roblox Account Manager AccountData.json."))
        })?;
    Ok(list
        .into_iter()
        .map(|a| {
            let cookie = a.security_token.filter(|t| !t.trim().is_empty());
            (cookie, ImportExtras { alias: a.alias.unwrap_or_default(), notes: a.description.unwrap_or_default() })
        })
        .collect())
}

/// Imports Roblox Account Manager's AccountData.json: plain, or DPAPI-encrypted by RAM for
/// this Windows user. One saved with a RAM password is refused (remove the password in RAM
/// first). Alias and Description become alias and notes.
#[tauri::command]
pub async fn accounts_import_ram(app: AppHandle, s: State<'_, App>, path: String) -> Result<ImportReport> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let meta = std::fs::metadata(&path).map_err(|e| {
        log::warn!("could not read RAM file metadata: {e}");
        AppError::Invalid(tr!("AltHarbor couldn't read that file."))
    })?;
    if meta.len() > 32 * 1024 * 1024 {
        return Err(AppError::Invalid(tr!("That file is too big to be an AccountData.json.")));
    }
    let data = zeroize::Zeroizing::new(std::fs::read(&path).map_err(|e| {
        log::warn!("could not read RAM file: {e}");
        AppError::Invalid(tr!("AltHarbor couldn't read that file."))
    })?);
    if data.starts_with(RAM_HEADER) {
        return Err(AppError::Invalid(tr!(
            "This file is locked with a Roblox Account Manager password. Remove the password in Roblox Account Manager, then import again."
        )));
    }
    let entries = match crate::vault::unprotect_with(&data, RAM_ENTROPY).inspect_err(|e| log::debug!("RAM file not DPAPI-readable: {e}")) {
        Ok(plain) => ram_accounts(&plain)?,
        Err(_) if data.trim_ascii_start().starts_with(b"[") || data.starts_with(b"\xEF\xBB\xBF") => ram_accounts(&data)?,
        Err(_) => {
            return Err(AppError::Invalid(tr!(
                "AltHarbor couldn't decrypt this file. It must come from Roblox Account Manager on this PC, signed in as the same Windows user."
            )));
        }
    };
    let mut cookies = Vec::new();
    let mut failed = 0;
    for (cookie, extras) in entries {
        match cookie.as_deref().map(normalize_cookie) {
            Some(Ok(c)) => cookies.push((c, extras)),
            _ => failed += 1,
        }
    }
    if failed > 0 {
        log::debug!("RAM import: {failed} entries with a blank or malformed cookie");
    }
    let mut report = import_cookies(&app, &s, cookies).await?;
    report.failed += failed;
    Ok(report)
}

/// A locked vault is for looking at nothing and changing nothing.
pub(super) fn unlocked(s: &App) -> Result<()> {
    if s.vault.is_locked() { Err(AppError::Locked) } else { Ok(()) }
}

/// These run on the main thread: a list no UI can make would freeze the window.
pub(super) fn not_too_many(ids: &[i64]) -> Result<()> {
    if ids.len() > 20_000 { Err(AppError::Internal("too many ids".into())) } else { Ok(()) }
}

#[tauri::command]
pub fn account_update(app: AppHandle, s: State<'_, App>, id: i64, patch: AccountPatch) -> Result<AccountSummary> {
    unlocked(&s)?;
    if let Some(a) = &patch.launch_args {
        crate::launcher::launch_args(a)?;
    }
    if let Some(f) = patch.fps_cap {
        check_fps(f)?;
    }
    if let Some(f) = &patch.custom_flags {
        crate::launcher::flags::check(f)?;
    }
    s.db.update_account(id, &patch)?;
    accounts_changed(&app);
    s.db.account(id)
}

#[tauri::command]
pub fn accounts_reorder(app: AppHandle, s: State<'_, App>, ids: Vec<i64>) -> Result<()> {
    unlocked(&s)?;
    not_too_many(&ids)?;
    s.db.reorder_accounts(&ids)?;
    accounts_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn accounts_remove(app: AppHandle, s: State<'_, App>, ids: Vec<i64>) -> Result<()> {
    unlocked(&s)?;
    not_too_many(&ids)?;
    s.db.remove_accounts(&ids)?;
    accounts_changed(&app);
    // Off this thread: Browse, open as one of them, closes first, and removal retries for seconds.
    let dir = s.data_dir.clone();
    std::thread::spawn(move || ids.into_iter().for_each(|id| webview::remove_account_profile(&app, &dir, id)));
    Ok(())
}

/// Records the account's current ban, or clears an old one. A failed check leaves what was known:
/// the ban answer's shape is unverified, so it must never break the sign-in check.
async fn scan_ban(s: &App, id: i64, cookie: &Secret) {
    match s.api.ban(id, cookie).await {
        Ok(ban) => {
            let ban = ban.map(|b| AccountBan { reason: b.reason, ends_at: b.ends_at });
            if let Err(e) = s.db.set_ban(id, ban.as_ref()) {
                log::warn!("could not store the ban state of account {id}: {e}");
            }
        }
        Err(e) => log::debug!("ban check of account {id} failed: {e}"),
    }
}

/// Checks each cookie with Roblox (one at a time; the API client throttles).
/// `None` checks every account. Returns the full, updated list.
#[tauri::command]
pub async fn accounts_validate(app: AppHandle, s: State<'_, App>, ids: Option<Vec<i64>>) -> Result<Vec<AccountSummary>> {
    validate_accounts(&app, &s, ids).await
}

pub(crate) async fn validate_accounts(app: &AppHandle, s: &App, ids: Option<Vec<i64>>) -> Result<Vec<AccountSummary>> {
    let ids = match ids {
        Some(ids) => ids,
        None => s.db.accounts()?.iter().map(|a| a.id).collect(),
    };
    let (mut answered, mut last_err) = (0, None);
    for id in ids {
        // Removed while a long run was going: skip it.
        let (user_id, blob) = match s.db.account_cookie(id) {
            Err(AppError::NotFound) => continue,
            r => r?,
        };
        // One unreadable cookie must not stop the others from being checked; if none is, its error comes back.
        let cookie = match s.vault.decrypt_secret(&cookie_aad(user_id), &blob) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("could not decrypt the cookie of account {id}: {e}");
                last_err = Some(e);
                continue;
            }
        };
        let now = now_ms();
        let stored = match s.api.authenticated_user(id, &cookie).await {
            Ok((u, _)) if u.id == user_id => {
                scan_ban(s, id, &cookie).await;
                s.db.set_status(id, AccountStatus::Valid, now, Some(&u.name), Some(&u.display_name))
            }
            // The cookie signs in as someone else (e.g. an account switch in a browser).
            Ok(_) => s.db.set_status(id, AccountStatus::Invalid, now, None, None),
            Err(AppError::CookieInvalid | AppError::BoundSessionRequired) => {
                s.db.set_status(id, AccountStatus::Invalid, now, None, None)
            }
            Err(AppError::Challenge) => s.db.set_status(id, AccountStatus::Challenged, now, None, None),
            Err(e) => {
                log::warn!("could not validate account {id}: {e}");
                last_err = Some(e);
                continue;
            }
        };
        match stored {
            Err(AppError::NotFound) => continue,
            r => r?,
        }
        answered += 1;
    }
    accounts_changed(app);
    match last_err {
        Some(e) if answered == 0 => Err(e),
        _ => s.db.accounts(),
    }
}

/// Master mode asks for the password again; DPAPI mode asks Windows Hello.
pub(super) async fn reauth(app: &AppHandle, s: &App, password: Option<String>, prompt: &str) -> Result<()> {
    match s.vault.mode() {
        VaultMode::Master => {
            let rec = s.db.vault_record()?.ok_or(AppError::Internal("vault record missing".into()))?;
            s.vault.check_password(&rec, password.as_deref().ok_or(AppError::WrongPassword)?)
        }
        VaultMode::Dpapi => {
            let window = app.get_webview_window("main").ok_or(AppError::Internal("no main window".into()))?;
            crate::vault::windows_hello(&window, prompt).await
        }
    }
}

fn reveal_prompt() -> String {
    tr!("Confirm it's you to reveal a Roblox cookie.")
}

/// Records a dead or challenged cookie on the account (true when `e` was one).
pub(crate) fn record_cookie_error(app: &AppHandle, s: &App, id: i64, e: &AppError) -> Result<bool> {
    let status = match e {
        AppError::CookieInvalid | AppError::BoundSessionRequired => AccountStatus::Invalid,
        AppError::Challenge => AccountStatus::Challenged,
        _ => return Ok(false),
    };
    log::info!("account {id} marked {status:?}: {e}");
    s.db.set_status(id, status, now_ms(), None, None)?;
    accounts_changed(app);
    Ok(true)
}

pub(super) fn stored_cookie(s: &App, id: i64) -> Result<Secret> {
    let (user_id, blob) = s.db.account_cookie(id)?;
    s.vault.decrypt_secret(&cookie_aad(user_id), &blob)
}

/// The account's stored Roblox password (signup assistant or a restored backup), after the
/// same re-authentication as a cookie. `NotFound` when none is stored.
#[tauri::command]
pub async fn account_reveal_password(app: AppHandle, s: State<'_, App>, id: i64, password: Option<String>) -> Result<String> {
    reauth(&app, &s, password, "Confirm it's you to reveal a Roblox password.").await?;
    Ok(stored_password(&s, id)?.ok_or(AppError::NotFound)?.expose().to_owned())
}

/// Copies the stored password from Rust (kept out of clipboard history, cleared later).
#[tauri::command]
pub async fn account_copy_password(app: AppHandle, s: State<'_, App>, id: i64, password: Option<String>) -> Result<()> {
    reauth(&app, &s, password, "Confirm it's you to copy a Roblox password.").await?;
    copy_secret(&app, &s, stored_password(&s, id)?.ok_or(AppError::NotFound)?)
}

pub(super) fn stored_password(s: &App, id: i64) -> Result<Option<Secret>> {
    match s.db.account_password(id)? {
        Some((user_id, blob)) => Ok(Some(s.vault.decrypt_secret(&crate::signup::password_aad(user_id), &blob)?)),
        None => Ok(None),
    }
}

/// The shared resource monitor: system, manager (main + WebView2), clients, gate, advice, history.
#[tauri::command]
pub fn resources_status(s: State<'_, App>) -> crate::instances::pressure::PressureStatus {
    let policy = s.pressure.policy(&s);
    s.pressure.status(policy)
}

#[tauri::command]
pub fn resources_policy_set(s: State<'_, App>, policy: crate::instances::pressure::PressurePolicy) -> Result<crate::instances::pressure::PressureStatus> {
    s.pressure.set_policy(&s, policy)?;
    let policy = s.pressure.policy(&s);
    Ok(s.pressure.status(policy))
}

#[tauri::command]
pub async fn account_reveal_cookie(app: AppHandle, s: State<'_, App>, id: i64, password: Option<String>) -> Result<String> {
    reauth(&app, &s, password, &reveal_prompt()).await?;
    Ok(stored_cookie(&s, id)?.expose().to_owned())
}

/// Copies from Rust so the cookie never passes through the UI. `write_secret` keeps it out of
/// Windows clipboard history and cloud sync; the clipboard is cleared after the configured
/// delay, or at exit (`clear_copied_cookie`) if that comes first.
#[tauri::command]
pub async fn account_copy_cookie(app: AppHandle, s: State<'_, App>, id: i64, password: Option<String>) -> Result<()> {
    reauth(&app, &s, password, &reveal_prompt()).await?;
    copy_secret(&app, &s, stored_cookie(&s, id)?)
}

pub(super) fn copy_secret(app: &AppHandle, s: &App, secret: Secret) -> Result<()> {
    let secs = s.db.settings()?.clipboard_clear_seconds.max(5);
    app.clipboard().write_secret(secret.expose().to_owned()).map_err(|e| AppError::Internal(e.to_string()))?;
    *s.copied.lock().unwrap_or_else(|e| e.into_inner()) = Some(secret);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs as u64)).await;
        clear_copied_cookie(&app);
    });
    Ok(())
}

/// Clears the clipboard if it still holds the last copied cookie.
pub fn clear_copied_cookie(app: &AppHandle) {
    let s = app.state::<App>();
    let Some(cookie) = s.copied.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        log::debug!("clipboard: nothing copied to clear");
        return;
    };
    match app.clipboard().read_text() {
        Ok(t) if t == cookie.expose() => match app.clipboard().clear() {
            Ok(()) => log::debug!("clipboard: cleared the copied secret"),
            Err(e) => log::warn!("could not clear the copied cookie from the clipboard: {e}"),
        },
        Ok(_) => log::debug!("clipboard: holds other text; left as it is"),
        Err(e) => log::warn!("could not read the clipboard to clear the copied cookie: {e}"),
    }
}

/// "Export cookies": the chosen accounts' (all with None) cookies as `username:cookie` lines in a
/// file under `<data dir>\exports`, selected in Explorer and deleted after
/// `cookie_export::DELETE_AFTER`. Same check as revealing one cookie. A locked vault fails it all;
/// an account whose cookie can't be read is skipped.
#[tauri::command]
pub async fn accounts_export_cookies(app: AppHandle, s: State<'_, App>, account_ids: Option<Vec<i64>>, password: Option<String>) -> Result<CookieExport> {
    reauth(&app, &s, password, &tr!("Confirm it's you to export Roblox cookies.")).await?;
    let mut found = Vec::new();
    let mut skipped = 0u32;
    for a in s.db.accounts()?.into_iter().filter(|a| account_ids.as_ref().is_none_or(|ids| ids.contains(&a.id))) {
        match stored_cookie(&s, a.id) {
            Ok(cookie) => found.push((a.username, cookie)),
            Err(e @ AppError::Locked) => return Err(e),
            Err(e) => {
                log::warn!("cookie export: account {} skipped: {e}", a.id);
                skipped += 1;
            }
        }
    }
    if found.is_empty() {
        return Err(crate::cookie_export::none_to_export());
    }
    let path = crate::cookie_export::write(&s.data_dir, &crate::cookie_export::lines(&found))?;
    log::info!("cookie export: {} account(s) written, {skipped} skipped", found.len());
    reveal(&app, &path);
    let forget = path.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(crate::cookie_export::DELETE_AFTER).await;
        crate::cookie_export::forget(&forget);
    });
    Ok(CookieExport {
        path: path.display().to_string(),
        count: found.len() as u32,
        skipped,
        deletes_at: now_ms() + crate::cookie_export::DELETE_AFTER.as_millis() as i64,
    })
}

/// Deletes the cookie exports this run wrote (never another file).
#[tauri::command]
pub fn cookie_export_delete() -> Result<u32> {
    crate::cookie_export::delete_all().map(|n| n as u32)
}

/// Selects the newest cookie export in Explorer again.
#[tauri::command]
pub fn cookie_export_reveal(app: AppHandle) -> Result<()> {
    let path = crate::cookie_export::newest().ok_or_else(|| AppError::Invalid(tr!("The exported file is gone.")))?;
    reveal(&app, &path);
    Ok(())
}

/// Opens Explorer with `path` selected; logged, not an error (the path is shown anyway).
fn reveal(app: &AppHandle, path: &std::path::Path) {
    use tauri_plugin_opener::OpenerExt;
    if let Err(e) = app.opener().reveal_item_in_dir(path) {
        log::warn!("could not show the cookie export in Explorer: {e}");
    }
}

// ---------- account info ----------

const HEADSHOT_TTL_MS: i64 = 6 * 60 * 60 * 1000;

pub(super) fn presence_of(p: UserPresence) -> Presence {
    Presence {
        kind: PresenceKind::from_code(p.user_presence_type),
        last_location: p.last_location,
        place_id: p.place_id,
        root_place_id: p.root_place_id,
        universe_id: p.universe_id,
        game_id: p.game_id,
    }
}

/// The info panel. Served from the cache unless `refresh` or older than `cache_minutes`.
/// Each part is fetched on its own; parts Roblox doesn't answer are listed in `unavailable`.
#[tauri::command]
pub async fn account_info(app: AppHandle, s: State<'_, App>, id: i64, refresh: bool) -> Result<AccountInfo> {
    let a = s.db.account(id)?;
    let key = format!("info:{}", a.user_id);
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    if !refresh
        && let Some((json, _)) = s.db.cache_get(&key, ttl, now_ms())?
        && let Ok(mut info) = serde_json::from_str::<AccountInfo>(&json).inspect_err(|e| {
            log::debug!("cached info of account {id} unreadable: {:?} at {}:{}", e.classify(), e.line(), e.column())
        })
    {
        // Presence goes stale long before the rest: re-ask (self-view) once a minute at most.
        if now_ms() - info.fetched_at > 60_000
            && let Ok(rows) = s.api.presence(id, &stored_cookie(&s, id)?, &[a.user_id]).await
        {
            info.presence = rows.into_iter().find(|p| p.user_id == a.user_id).map(presence_of);
        }
        return Ok(info);
    }
    let cookie = stored_cookie(&s, id)?;
    let uid = a.user_id;
    let one = [uid];
    let (details, heads, robux, premium, plus, counts, presence, email, two_step) = tokio::join!(
        s.api.user_details(id, Some(&cookie), uid),
        s.api.headshots(&one),
        s.api.robux(id, &cookie),
        s.api.premium(id, &cookie, uid),
        s.api.plus(&one),
        s.api.social_counts(uid),
        s.api.presence(id, &cookie, &one),
        s.api.email_verified(id, &cookie),
        s.api.two_step_methods(id, &cookie, uid),
    );
    let mut unavailable = Vec::new();
    let mut part = |name: &str, ok: bool| {
        if !ok {
            unavailable.push(name.to_owned());
        }
    };
    part("profile", details.is_ok());
    part("avatar", heads.as_ref().is_ok_and(|h| h.contains_key(&uid)));
    part("robux", robux.is_ok());
    part("friends", counts.is_ok());
    part("presence", presence.as_ref().is_ok_and(|p| !p.is_empty()));
    part("email", email.is_ok());
    part("2-step", two_step.is_ok());
    let subscription = match (plus.as_ref().ok().and_then(|p| p.get(&uid).copied()), premium.as_ref().ok().copied()) {
        (Some(true), _) => Some(Subscription::Plus),
        (_, Some(true)) => Some(Subscription::Premium),
        (Some(false), _) => Some(Subscription::None),
        (None, _) => None,
    };
    part("subscription", subscription.is_some());

    // Robux needs the cookie, so it is the probe: a dead or challenged cookie is reported (and
    // recorded) instead of showing a half-empty panel; so is being entirely offline. Neither
    // is cached. Public parts still answer anonymously when the cookie is dead.
    let robux = match robux {
        Ok(r) => Some(r),
        Err(e) => {
            if record_cookie_error(&app, &s, id, &e)? || unavailable.len() == 8 {
                return Err(e);
            }
            None
        }
    };
    let details = details.ok();
    let counts = counts.ok();
    let info = AccountInfo {
        account_id: id,
        user_id: uid,
        username: details.as_ref().map_or(a.username.clone(), |d| d.name.clone()),
        display_name: details.as_ref().map_or(a.display_name.clone(), |d| d.display_name.clone()),
        description: details.as_ref().map(|d| d.description.clone()).unwrap_or_default(),
        created: details.as_ref().and_then(|d| d.created.clone()),
        is_banned: details.as_ref().is_some_and(|d| d.is_banned),
        verified_badge: details.as_ref().is_some_and(|d| d.has_verified_badge),
        headshot_url: heads.ok().and_then(|mut h| h.remove(&uid)),
        robux,
        subscription,
        friends: counts.map(|c| c.friends),
        followers: counts.map(|c| c.followers),
        following: counts.map(|c| c.following),
        email_verified: email.ok(),
        two_step_methods: two_step.ok(),
        presence: presence.ok().and_then(|p| p.into_iter().find(|p| p.user_id == uid)).map(presence_of),
        fetched_at: now_ms(),
        unavailable,
    };
    let json = serde_json::to_string(&info).map_err(|e| AppError::Internal(e.to_string()))?;
    s.db.cache_put(&key, &json, info.fetched_at)?;
    if let Some(url) = &info.headshot_url {
        s.db.cache_put(&format!("headshot:{uid}"), url, info.fetched_at)?;
    }
    Ok(info)
}

/// Avatar URLs for every account (cached 6 h); one batched call for the missing ones.
#[tauri::command]
pub async fn accounts_headshots(s: State<'_, App>, refresh: bool) -> Result<Vec<Headshot>> {
    let now = now_ms();
    let accounts = s.db.accounts()?;
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for a in &accounts {
        match s.db.cache_get(&format!("headshot:{}", a.user_id), HEADSHOT_TTL_MS, now)? {
            Some((url, _)) if !refresh => out.push(Headshot { account_id: a.id, url }),
            _ => missing.push(a.user_id),
        }
    }
    if !missing.is_empty() {
        // Offline or rate limited: still show the avatars we have.
        match s.api.headshots(&missing).await {
            Ok(urls) => {
                for a in accounts.iter().filter(|a| missing.contains(&a.user_id)) {
                    if let Some(url) = urls.get(&a.user_id) {
                        s.db.cache_put(&format!("headshot:{}", a.user_id), url, now)?;
                        out.push(Headshot { account_id: a.id, url: url.clone() });
                    }
                }
            }
            Err(e) => log::warn!("could not fetch avatars: {e}"),
        }
    }
    Ok(out)
}

/// Presence of the given accounts (the rows on screen), each asked with its own cookie:
/// Roblox hides friends-only presence and game details from other viewers. Accounts whose
/// cookie isn't valid, or whose call fails, are left out.
#[tauri::command]
pub async fn accounts_presence(s: State<'_, App>, ids: Vec<i64>) -> Result<Vec<AccountPresence>> {
    let mut out = Vec::new();
    for a in s.db.accounts()?.into_iter().filter(|a| ids.contains(&a.id) && a.status == AccountStatus::Valid) {
        let cookie = match stored_cookie(&s, a.id) {
            Ok(c) => c,
            Err(AppError::Locked) => continue,
            Err(e) => {
                log::debug!("presence: cookie of account {} unusable: {e}", a.id);
                continue;
            }
        };
        match s.api.presence(a.id, &cookie, &[a.user_id]).await {
            Ok(rows) => out.extend(
                rows.into_iter()
                    .find(|p| p.user_id == a.user_id)
                    .map(|p| AccountPresence { account_id: a.id, presence: presence_of(p) }),
            ),
            Err(e) => log::info!("presence of account {} unavailable: {e}", a.id),
        }
    }
    Ok(out)
}

/// The most accounts one "make friends" run takes.
pub const BEFRIEND_MAX: usize = 20;

/// Friends the given valid accounts with each other: for each pair, the first sends a request
/// and the second accepts it, each with its own cookie. Pairs already friends are skipped; a
/// pending request is just accepted. A captcha stops that account sending (never solved here,
/// it can still accept); a dead cookie marks it invalid. Everything else counts as failed and the run goes on.
#[tauri::command]
pub async fn accounts_befriend(app: AppHandle, s: State<'_, App>, ids: Vec<i64>) -> Result<FriendReport> {
    use crate::roblox_api::types::FriendStatus;
    unlocked(&s)?;
    // (account id, Roblox user id)
    let accts: Vec<(i64, i64)> = s
        .db
        .accounts()?
        .into_iter()
        .filter(|a| ids.contains(&a.id) && a.status == AccountStatus::Valid)
        .map(|a| (a.id, a.user_id))
        .collect();
    // Pairs grow with the square: 20 accounts are 190 pairs, already minutes of Roblox calls.
    // shortcut: no progress events, add them if a capped run still feels stuck.
    if accts.len() > BEFRIEND_MAX {
        return Err(AppError::Invalid(tr!("Make friends takes up to {max} accounts at a time.", max = BEFRIEND_MAX)));
    }
    // Read right before each call, not once: Roblox may rotate a cookie mid-run (the store gets the new one).
    let cookie = |id: i64| stored_cookie(&s, id).map_err(|e| (id, e));
    let api = &s.api;
    // `by` accepts `from`'s request.
    let accept = |by: i64, from_user: i64| async move {
        let c = cookie(by)?;
        api.accept_friend(by, &c, from_user).await.map_err(|e| (by, e))
    };
    let mut report = FriendReport::default();
    // Dead cookies make no more calls; a captcha only stops new requests (accepting still works).
    let mut dead = std::collections::HashSet::new();
    let mut captcha = std::collections::HashSet::new();
    type Ids = std::collections::HashSet<i64>;
    let note = |report: &mut FriendReport, dead: &mut Ids, captcha: &mut Ids, id: i64, e: AppError| -> Result<()> {
        if matches!(e, AppError::Challenge) {
            if captcha.insert(id) {
                report.challenged.push(id);
            }
        } else if matches!(e, AppError::CookieInvalid | AppError::BoundSessionRequired) {
            dead.insert(id);
            record_cookie_error(&app, &s, id, &e)?;
        } else {
            log::info!("befriend: account {id}: {e}");
        }
        Ok(())
    };
    for (i, &(a_id, a_user)) in accts.iter().enumerate() {
        // A run is activity: minutes of calls must not auto-lock under it. A lock by hand still stops it.
        unlocked(&s)?;
        s.vault.touch();
        let rest = &accts[i + 1..];
        let others: Vec<i64> = rest.iter().map(|b| b.1).collect();
        let statuses = if dead.contains(&a_id) {
            None
        } else {
            let asked = async {
                let c = cookie(a_id)?;
                api.friend_statuses(a_id, &c, a_user, &others).await.map_err(|e| (a_id, e))
            };
            match asked.await {
                Ok(m) => Some(m),
                Err((id, e)) => {
                    note(&mut report, &mut dead, &mut captcha, id, e)?;
                    None
                }
            }
        };
        let Some(statuses) = statuses else {
            report.failed += rest.len() as u32;
            continue;
        };
        for &(b_id, b_user) in rest {
            let status = statuses.get(&b_user).copied().unwrap_or(FriendStatus::NotFriends);
            let step = befriend_step(status, dead.contains(&a_id), captcha.contains(&a_id), dead.contains(&b_id));
            let done = match step {
                BefriendStep::Skip => {
                    report.already += 1;
                    continue;
                }
                BefriendStep::Fail => {
                    report.failed += 1;
                    continue;
                }
                BefriendStep::Accept { by_b: false } => accept(a_id, b_user).await,
                BefriendStep::Accept { by_b: true } => accept(b_id, a_user).await,
                BefriendStep::RequestThenAccept => {
                    let sent = async {
                        let c = cookie(a_id)?;
                        api.request_friendship(a_id, &c, b_user).await.map_err(|e| (a_id, e))
                    };
                    match sent.await {
                        Ok(()) => accept(b_id, a_user).await,
                        Err(e) => Err(e),
                    }
                }
            };
            match done {
                Ok(()) => report.added += 1,
                Err((id, e)) => {
                    report.failed += 1;
                    note(&mut report, &mut dead, &mut captcha, id, e)?;
                }
            }
        }
    }
    Ok(report)
}

/// What "make friends" does for one pair (A earlier in the list, B later).
#[derive(Debug, PartialEq, Eq)]
enum BefriendStep {
    /// Already friends.
    Skip,
    /// The account that would make the call is blocked.
    Fail,
    /// Accept the pending request: by B when A asked, else by A.
    Accept { by_b: bool },
    /// A sends a request, B accepts it.
    RequestThenAccept,
}

/// Picks the step for one pair. A dead cookie blocks every call; a captcha only blocks sending.
fn befriend_step(status: crate::roblox_api::types::FriendStatus, a_dead: bool, a_captcha: bool, b_dead: bool) -> BefriendStep {
    use crate::roblox_api::types::FriendStatus;
    match status {
        FriendStatus::Friends => BefriendStep::Skip,
        // B asked A: A accepts.
        FriendStatus::RequestReceived if a_dead => BefriendStep::Fail,
        FriendStatus::RequestReceived => BefriendStep::Accept { by_b: false },
        // A asked B: B accepts.
        FriendStatus::RequestSent if b_dead => BefriendStep::Fail,
        FriendStatus::RequestSent => BefriendStep::Accept { by_b: true },
        FriendStatus::NotFriends if a_dead || a_captcha || b_dead => BefriendStep::Fail,
        FriendStatus::NotFriends => BefriendStep::RequestThenAccept,
    }
}

#[cfg(test)]
mod befriend_tests {
    use super::{BefriendStep as S, befriend_step};
    use crate::roblox_api::types::FriendStatus as F;

    #[test]
    fn friends_always_skip() {
        for (a, c, b) in [(false, false, false), (true, true, true), (false, true, false)] {
            assert_eq!(befriend_step(F::Friends, a, c, b), S::Skip);
        }
    }

    #[test]
    fn received_is_accepted_by_a() {
        assert_eq!(befriend_step(F::RequestReceived, false, false, false), S::Accept { by_b: false });
        // A captcha on A or a dead B does not stop A accepting.
        assert_eq!(befriend_step(F::RequestReceived, false, true, false), S::Accept { by_b: false });
        assert_eq!(befriend_step(F::RequestReceived, false, false, true), S::Accept { by_b: false });
        assert_eq!(befriend_step(F::RequestReceived, true, false, false), S::Fail);
    }

    #[test]
    fn sent_is_accepted_by_b() {
        assert_eq!(befriend_step(F::RequestSent, false, false, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, true, false, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, false, true, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, false, false, true), S::Fail);
    }

    #[test]
    fn new_request_needs_both_and_no_captcha_on_a() {
        assert_eq!(befriend_step(F::NotFriends, false, false, false), S::RequestThenAccept);
        assert_eq!(befriend_step(F::NotFriends, true, false, false), S::Fail);
        assert_eq!(befriend_step(F::NotFriends, false, true, false), S::Fail);
        assert_eq!(befriend_step(F::NotFriends, false, false, true), S::Fail);
    }
}

/// Blocking (never on an async thread): keeps `last`, the cookie a Browse page ended with, when it
/// still signs in as `user_id` (Roblox may have rotated it, or the user signed in again or solved
/// a challenge there) and marks the account valid; a sign-out or account switch there is logged
/// and the stored cookie left as it was.
pub(crate) fn keep_session_cookie(app: &AppHandle, id: i64, user_id: i64, last: Secret) {
    tauri::async_runtime::block_on(async move {
        let s = app.state::<App>();
        // The row may have been removed (and its id reused) while Browse was open.
        match s.db.account(id) {
            Ok(a) if a.user_id == user_id => {}
            Ok(_) | Err(AppError::NotFound) => return,
            Err(e) => {
                log::debug!("Browse for account {id}: could not read the account: {e}");
                return;
            }
        }
        match s.api.authenticated_user(0, &last).await {
            Ok((u, rotated)) if u.id == user_id => {
                s.store_rotated(id, rotated.unwrap_or(last));
                if let Err(e) = s.db.set_status(id, AccountStatus::Valid, now_ms(), Some(&u.name), Some(&u.display_name)) {
                    log::warn!("could not mark account {id} valid after Browse: {e}");
                }
            }
            Ok(_) => log::warn!("Browse for account {id} ended signed in as another user; cookie not changed"),
            Err(e) => log::warn!("Browse for account {id} ended with an unusable cookie ({e}); cookie not changed"),
        }
        accounts_changed(app);
    });
}

// ---------- groups ----------

#[tauri::command(async)]
pub fn groups_list(s: State<'_, App>) -> Result<Vec<Group>> {
    s.db.groups()
}

#[tauri::command]
pub fn group_save(app: AppHandle, s: State<'_, App>, input: GroupInput) -> Result<Group> {
    unlocked(&s)?;
    let g = s.db.save_group(&input)?;
    accounts_changed(&app);
    Ok(g)
}

#[tauri::command]
pub fn group_remove(app: AppHandle, s: State<'_, App>, id: i64) -> Result<()> {
    unlocked(&s)?;
    s.db.remove_group(id)?;
    accounts_changed(&app);
    Ok(())
}
