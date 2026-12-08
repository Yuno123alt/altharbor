//! Backup export and import.

use super::*;

// ---------- backup ----------

const MIN_BACKUP_PASSWORD: usize = 8;

#[tauri::command]
pub async fn backup_export(
    app: AppHandle,
    s: State<'_, App>,
    path: String,
    password: String,
    current_password: Option<String>,
    account_ids: Option<Vec<i64>>,
) -> Result<u32> {
    if password.chars().count() < MIN_BACKUP_PASSWORD {
        return Err(AppError::Invalid(tr!("Use at least {min} characters for the backup password.", min = MIN_BACKUP_PASSWORD)));
    }
    // Exporting hands out every cookie, so it needs the same check as reveal.
    reauth(&app, &s, current_password, &tr!("Confirm it's you to export your Roblox accounts.")).await?;
    let groups = s.db.groups()?;
    let name_of = |gid: i64| groups.iter().find(|g| g.id == gid).map(|g| g.name.clone());
    let mut accounts = Vec::new();
    for a in s.db.accounts()? {
        if account_ids.as_ref().is_some_and(|ids| !ids.contains(&a.id)) {
            continue;
        }
        let cookie = stored_cookie(&s, a.id).map_err(|e| unreadable_for_export(e, &a.username))?;
        let stored_pw = stored_password(&s, a.id).map_err(|e| unreadable_for_export(e, &a.username))?;
        accounts.push(BackupAccount {
            password: stored_pw.map(|p| p.expose().to_owned().into()),
            user_id: a.user_id,
            username: a.username,
            display_name: a.display_name,
            alias: a.alias,
            notes: a.notes,
            color: a.color,
            favourite: a.favourite,
            sort_order: a.sort_order,
            groups: a.group_ids.iter().filter_map(|g| name_of(*g)).collect(),
            cookie: cookie.expose().to_owned().into(),
            allow_disconnect: Some(a.allow_disconnect),
            launch_args: a.launch_args,
            discord_muted: a.discord_muted,
            fps_cap: a.fps_cap,
            full_quality: a.full_quality,
            main: a.main,
            pinned: Some(a.pinned),
            custom_flags: Some(a.custom_flags),
        });
    }
    // By user id: ids don't survive a move to another PC.
    let user_of = |id: i64| accounts.iter().find(|a| s.db.account_id_for_user(a.user_id).ok().flatten() == Some(id)).map(|a| a.user_id);
    let mut favourites = Vec::new();
    for row in s.db.favourites()? {
        let f = favourite_of(&s, row)?;
        favourites.push(backup::BackupFavourite { name: f.name, target: f.target, user_ids: f.account_ids.iter().filter_map(|id| user_of(*id)).collect(), in_tray: f.in_tray });
    }
    let count = accounts.len() as u32;
    let payload = BackupPayload {
        version: 1,
        exported_at: now_ms(),
        accounts,
        groups: groups.iter().map(|g| BackupGroup { name: g.name.clone(), color: g.color.clone(), sort_order: g.sort_order }).collect(),
        favourites,
    };
    backup::write(Path::new(&path), &password, &payload)?;
    Ok(count)
}

/// One account whose stored cookie or password won't decrypt stops the whole export before any file
/// is written; say so and name it, instead of a bare "Encryption failed.".
pub(super) fn unreadable_for_export(e: AppError, username: &str) -> AppError {
    match e {
        AppError::Crypto => AppError::Invalid(tr!(
            "Nothing was exported: the saved sign-in of @{name} can't be read on this PC. Remove that account or add it again, then export.",
            name = username
        )),
        e => e,
    }
}

/// What a backup entry must be before any of the file is applied: within what storage accepts,
/// so a file is refused here, before any sign-in check, and never halfway through writing.
pub(super) fn check_backup(p: &backup::BackupPayload) -> Result<()> {
    let bad = |t: &str, max: usize| t.chars().count() > max;
    let wrong = p.version != 1 || p.accounts.iter().any(|a| a.user_id <= 0 || bad(&a.username, 64) || bad(&a.display_name, 64));
    if wrong {
        return Err(AppError::Invalid(tr!("This isn't a AltHarbor backup.")));
    }
    let group = |n: &str| n.trim().is_empty() || bad(n.trim(), crate::storage::MAX_GROUP_NAME);
    if p.groups.iter().map(|g| g.name.as_str()).chain(p.accounts.iter().flat_map(|a| a.groups.iter().map(String::as_str))).any(group) {
        return Err(AppError::Invalid(tr!(
            "Nothing was imported: this backup has a group name that is empty or longer than {max} characters.",
            max = crate::storage::MAX_GROUP_NAME
        )));
    }
    if p.favourites.iter().any(|f| f.name.trim().is_empty() || bad(f.name.trim(), crate::storage::MAX_FAVOURITE_NAME)) {
        return Err(AppError::Invalid(tr!(
            "Nothing was imported: this backup has a favourite name that is empty or longer than {max} characters.",
            max = crate::storage::MAX_FAVOURITE_NAME
        )));
    }
    for a in &p.accounts {
        if let Some(args) = &a.launch_args {
            crate::launcher::launch_args(args)?;
        }
        if let Some(fps) = a.fps_cap {
            check_fps(fps)?;
        }
        if let Some(f) = &a.custom_flags {
            crate::launcher::flags::check(f)?;
        }
    }
    p.accounts.iter().try_for_each(|a| crate::storage::check_meta(&AccountMeta { alias: a.alias.clone(), notes: a.notes.clone(), color: a.color.clone(), favourite: a.favourite }))
}

/// Imports a backup in two steps. First, with nothing written: the whole file is checked, a
/// cookie that would replace a stored account's is proven to sign in as that account (network),
/// and cookies, passwords and favourite targets are encrypted. Then everything is written in one
/// database transaction (`Db::import_backup`): all of it, or on any error none of it.
#[tauri::command]
pub async fn backup_import(app: AppHandle, s: State<'_, App>, path: String, password: String, on_conflict: ConflictPolicy) -> Result<ImportReport> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let payload = backup::read(Path::new(&path), &password)?;
    // The file comes from anyone, and its password with it: all of it is checked before anything
    // is written, so a bad entry leaves nothing half done.
    check_backup(&payload)?;
    let mut report = ImportReport::default();
    let mut plan = Vec::new();
    for a in &payload.accounts {
        let existing = s.db.account_id_for_user(a.user_id)?;
        if existing.is_some() && on_conflict == ConflictPolicy::Skip {
            report.skipped += 1;
            continue;
        }
        let Ok(mut cookie) = normalize_cookie(&a.cookie) else {
            report.failed += 1;
            continue;
        };
        // Over a stored cookie only if this one really signs in as that user: else it would
        // destroy the only copy. Anything else (other user, dead cookie, no network) keeps the row.
        if existing.is_some() {
            match s.api.authenticated_user(0, &cookie).await {
                Ok((u, rotated)) if u.id == a.user_id => cookie = rotated.unwrap_or(cookie),
                _ => {
                    report.failed += 1;
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let password = a
            .password
            .as_ref()
            .filter(|p| !p.is_empty() && p.chars().count() <= 256)
            .map(|pw| s.vault.encrypt(&crate::signup::password_aad(a.user_id), pw.as_bytes()))
            .transpose()?;
        plan.push(crate::storage::ImportAccount {
            user_id: a.user_id,
            username: a.username.clone(),
            display_name: a.display_name.clone(),
            cookie: s.vault.encrypt(&cookie_aad(a.user_id), cookie.expose().as_bytes())?,
            replaces: existing.is_some(),
            meta: AccountMeta { alias: a.alias.clone(), notes: a.notes.clone(), color: a.color.clone(), favourite: a.favourite },
            password,
            groups: a.groups.clone(),
            // A backup from before 0.7 never held these: what the account has now stays.
            patch: a.allow_disconnect.is_some().then(|| AccountPatch {
                allow_disconnect: a.allow_disconnect,
                launch_args: Some(a.launch_args.clone().unwrap_or_default()),
                discord_muted: Some(a.discord_muted),
                fps_cap: Some(a.fps_cap.unwrap_or(0)),
                full_quality: Some(a.full_quality),
                pinned: a.pinned,
                custom_flags: a.custom_flags.clone(),
                ..Default::default()
            }),
            main: a.main,
        });
    }
    let mut favourites = Vec::new();
    for f in &payload.favourites {
        let json = zeroize::Zeroizing::new(serde_json::to_vec(&f.target).map_err(|e| AppError::Internal(e.to_string()))?);
        favourites.push(crate::storage::ImportFavourite { name: f.name.clone(), target: s.vault.encrypt(FAVOURITE_AAD, &json)?, user_ids: f.user_ids.clone(), in_tray: f.in_tray });
    }
    let groups: Vec<(String, Option<String>)> = payload.groups.iter().map(|g| (g.name.clone(), g.color.clone())).collect();
    let written = s.db.import_backup(&groups, &plan, &favourites).map_err(|e| {
        log::warn!("backup import rolled back: {}", e.kind());
        AppError::Invalid(tr!("Nothing was imported, and nothing on this PC changed: {why}", why = e))
    })?;
    report.added = written.added;
    report.updated = written.updated;
    report.skipped += written.skipped;
    crate::tray::refresh(&app);
    accounts_changed(&app);
    Ok(report)
}
