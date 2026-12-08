use super::*;

#[test]
fn existing_settings_keep_harbor_and_christmas_is_remembered() {
    use crate::model::{Style, Theme};
    // Saved before the Christmas theme existed: Harbor, their light theme kept.
    let old = readable_settings(r##"{"theme":"light","accent":"#4f8cff"}"##).unwrap();
    assert_eq!((old.style, old.decorations, old.theme, old.accent.as_str()), (Style::Harbor, true, Theme::Light, "#4f8cff"));
    let xmas = readable_settings(r#"{"style":"christmas","decorations":false}"#).unwrap();
    assert_eq!((xmas.style, xmas.decorations), (Style::Christmas, false));
    // A look this version doesn't know: Harbor, the rest kept.
    let odd = readable_settings(r#"{"style":"easter","decorations":false}"#).unwrap();
    assert_eq!((odd.style, odd.decorations), (Style::Harbor, false));
}

#[test]
fn one_bad_setting_keeps_the_others() {
    let v = readable_settings(r#"{"autoLockMinutes":7,"theme":"neon","launchDelayMs":9000}"#).unwrap();
    assert_eq!((v.auto_lock_minutes, v.launch_delay_ms), (7, 9000));
    assert_eq!(v.theme, Settings::default().theme);
}

#[test]
fn a_removed_accounts_id_is_never_used_again() {
    let db = Db::open_in_memory().unwrap();
    let add = |user: i64| {
        db.upsert_account(&NewAccount { user_id: user, username: "u", display_name: "d", cookie: b"x", status: AccountStatus::Unknown, checked_at: None }).unwrap()
    };
    let (a, b) = (add(1), add(2));
    let f = db.save_favourite(None, "f", b"t", &[a, b], false).unwrap();
    db.remove_accounts(&[b]).unwrap();
    assert_eq!(db.favourites().unwrap().iter().find(|x| x.id == f).unwrap().account_ids, [a]);
    // Its last account gone, the profile stays: destination only, its destination kept.
    db.remove_accounts(&[a]).unwrap();
    let left = db.favourites().unwrap().into_iter().find(|x| x.id == f).unwrap();
    assert_eq!((left.account_ids.len(), left.target.as_slice()), (0, &b"t"[..]));
    let c = add(3);
    assert!(c > b, "{c} after {b}");
    // The same user added again is new too, and an update keeps its id.
    assert_eq!(add(3), c);
}

fn add(db: &Db, user_id: i64) -> i64 {
    let name = format!("user{user_id}");
    db.upsert_account(&NewAccount {
        user_id,
        username: &name,
        display_name: &name,
        cookie: b"blob",
        status: AccountStatus::Unknown,
        checked_at: None,
    })
    .unwrap()
}

fn group(db: &Db, name: &str) -> i64 {
    db.save_group(&GroupInput { id: None, name: name.into(), color: None }).unwrap().id
}

fn order(db: &Db) -> Vec<i64> {
    db.accounts().unwrap().iter().map(|a| a.id).collect()
}

fn patch(f: fn(&mut AccountPatch)) -> AccountPatch {
    let mut p = AccountPatch::default();
    f(&mut p);
    p
}

fn is_invalid<T>(r: Result<T>) -> bool {
    matches!(r, Err(AppError::Invalid(_)))
}

#[test]
fn opens_migrated_in_memory() {
    let db = Db::open_in_memory().unwrap();
    assert!(db.accounts().unwrap().is_empty());
    assert!(db.groups().unwrap().is_empty());
    assert!(db.vault_record().unwrap().is_none());
}

#[test]
fn automatic_install_is_on_only_for_new_profiles_and_choices_stay() {
    let dir = std::env::temp_dir().join(format!("roalt-test-{}", uuid::Uuid::new_v4()));
    // A new profile: on, and still on after a restart.
    let fresh = dir.join("fresh").join("roalt.db");
    let new = Db::open(&fresh).unwrap().settings().unwrap();
    assert!(new.self_update && new.auto_install, "new profile: checks and automatic installation on");
    assert!(!Settings::default().self_update && !Settings::default().auto_install, "unreadable settings fall back to off");
    assert!(Db::open(&fresh).unwrap().settings().unwrap().auto_install, "new profile after a restart: on");
    // Profiles from before the switch, as an older AltHarbor stored them (no autoInstall key).
    for (name, checks) in [("check-only", true), ("checks-off", false)] {
        let path = dir.join(name).join("roalt.db");
        {
            let db = Db::open(&path).unwrap();
            db.set_setting_value(AUTO_INSTALL_ONCE, None).unwrap();
            let old = format!(r#"{{"selfUpdate":{checks},"autoLockMinutes":7}}"#);
            db.set_setting_value("settings", Some(&old)).unwrap();
        }
        let s = Db::open(&path).unwrap().settings().unwrap();
        assert!(!s.auto_install, "{name}: never becomes automatic by itself");
        assert_eq!((s.self_update, s.auto_lock_minutes), (checks, 7), "{name}: its other choices stay");
        // Turned on later: stays on (the change happens once).
        let db = Db::open(&path).unwrap();
        db.save_settings(&Settings { auto_install: true, ..s }).unwrap();
        drop(db);
        assert!(Db::open(&path).unwrap().settings().unwrap().auto_install, "{name}: a later choice stays");
    }
    // A profile from before that never saved settings checks only, too.
    let bare = dir.join("bare").join("roalt.db");
    {
        let db = Db::open(&bare).unwrap();
        db.set_setting_value(AUTO_INSTALL_ONCE, None).unwrap();
        db.conn().execute("DELETE FROM settings WHERE key = 'settings'", []).unwrap();
    }
    assert!(!Db::open(&bare).unwrap().settings().unwrap().auto_install);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opens_file_in_wal_and_reopens() {
    let dir = std::env::temp_dir().join(format!("roalt-test-{}", uuid::Uuid::new_v4()));
    let path = dir.join("nested").join("roalt.db");
    {
        let db = Db::open(&path).unwrap();
        add(&db, 1);
        let mode: String = db.conn().query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
    }
    assert_eq!(Db::open(&path).unwrap().accounts().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn copies_itself_while_open() {
    let dir = std::env::temp_dir().join(format!("roalt-test-{}", uuid::Uuid::new_v4()));
    let db = Db::open(&dir.join("roalt.db")).unwrap();
    add(&db, 1);
    add(&db, 2);
    let copy = dir.join("moved").join("roalt.db");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    db.copy_to(&copy, || Ok(())).unwrap();
    // The original keeps working; the copy has what it had then.
    add(&db, 3);
    let users = |db: &Db| db.accounts().unwrap().iter().map(|a| a.user_id).collect::<Vec<_>>();
    assert_eq!(users(&Db::open(&copy).unwrap()), [1, 2]);
    assert_eq!(users(&db), [1, 2, 3]);
    // Never over an existing database.
    assert!(db.copy_to(&copy, || Ok(())).is_err());
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn replaced_key_wrap_leaves_no_trace_on_disk() {
    let dir = std::env::temp_dir().join(format!("roalt-test-{}", uuid::Uuid::new_v4()));
    let path = dir.join("roalt.db");
    let old = b"OLD-DPAPI-WRAP-MARKER-0123456789".to_vec();
    let db = Db::open(&path).unwrap();
    db.save_vault_record(&VaultRecord { mode: VaultMode::Dpapi, wrapped_key: old.clone(), kdf: None }).unwrap();
    add(&db, 1);
    let master = VaultRecord {
        mode: VaultMode::Master,
        wrapped_key: vec![9; 64],
        kdf: Some(Kdf { salt: vec![7; 16], m_kib: 65536, t: 3, p: 4 }),
    };
    db.save_vault_record(&master).unwrap();
    // The process may exit without closing the connection: check the files as they are.
    for f in ["roalt.db", "roalt.db-wal"] {
        let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
        assert!(!bytes.windows(old.len()).any(|w| w == old.as_slice()), "old wrap left in {f}");
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

fn master_record(wrap: u8) -> VaultRecord {
    VaultRecord {
        mode: VaultMode::Master,
        wrapped_key: vec![wrap; 64],
        kdf: Some(Kdf { salt: vec![7; 16], m_kib: 65536, t: 3, p: 4 }),
    }
}

fn recovery_record(wrap: u8) -> RecoveryRecord {
    RecoveryRecord { wrapped_key: vec![wrap; 64], kdf: Kdf { salt: vec![8; 16], m_kib: 262144, t: 3, p: 4 } }
}

#[test]
fn recovery_record_outlives_a_password_change_but_not_master_mode() {
    let db = Db::open_in_memory().unwrap();
    assert_eq!(db.recovery_record().unwrap(), None);
    db.save_vault_record(&master_record(1)).unwrap();

    db.save_recovery_record(&recovery_record(2)).unwrap();
    assert_eq!(db.recovery_record().unwrap(), Some(recovery_record(2)));
    db.save_recovery_record(&recovery_record(3)).unwrap();
    assert_eq!(db.recovery_record().unwrap(), Some(recovery_record(3)), "one code at a time");

    db.save_vault_record(&master_record(4)).unwrap();
    assert_eq!(db.recovery_record().unwrap(), Some(recovery_record(3)), "a password change keeps it");

    db.save_vault_and_recovery(&master_record(5), &recovery_record(6)).unwrap();
    assert_eq!(db.vault_record().unwrap(), Some(master_record(5)));
    assert_eq!(db.recovery_record().unwrap(), Some(recovery_record(6)));

    db.save_vault_record(&VaultRecord { mode: VaultMode::Dpapi, wrapped_key: vec![9; 64], kdf: None }).unwrap();
    assert_eq!(db.recovery_record().unwrap(), None, "leaving master mode deletes it");
}

#[test]
fn saving_vault_and_recovery_is_all_or_nothing() {
    let db = Db::open_in_memory().unwrap();
    db.save_vault_record(&master_record(1)).unwrap();
    db.save_recovery_record(&recovery_record(2)).unwrap();
    db.conn().execute_batch("CREATE TRIGGER no_recovery BEFORE INSERT ON vault_recovery BEGIN SELECT RAISE(ABORT, 'no'); END;").unwrap();
    assert!(db.save_vault_and_recovery(&master_record(3), &recovery_record(4)).is_err());
    assert_eq!(db.vault_record().unwrap(), Some(master_record(1)), "the old password still opens it");
    assert_eq!(db.recovery_record().unwrap(), Some(recovery_record(2)), "and the old code");
}

#[test]
fn migration_keeps_an_existing_vault() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrations().to_version(&mut conn, 8).unwrap();
    conn.execute(
        "INSERT INTO vault (id, mode, wrapped_key, kdf_salt, kdf_m_kib, kdf_t, kdf_p) VALUES (1, 'master', ?1, ?2, 65536, 3, 4)",
        params![vec![1u8; 64], vec![7u8; 16]],
    )
    .unwrap();
    let db = Db::init(conn, None).unwrap();
    assert_eq!(db.vault_record().unwrap(), Some(master_record(1)));
    assert_eq!(db.recovery_record().unwrap(), None);
}

#[test]
fn replaced_recovery_wrap_leaves_no_trace_on_disk() {
    let dir = std::env::temp_dir().join(format!("roalt-test-{}", uuid::Uuid::new_v4()));
    let path = dir.join("roalt.db");
    let db = Db::open(&path).unwrap();
    db.save_vault_record(&master_record(1)).unwrap();
    let old = b"OLD-RECOVERY-WRAP-MARKER-0123456".to_vec();
    db.save_recovery_record(&RecoveryRecord { wrapped_key: old.clone(), ..recovery_record(2) }).unwrap();
    add(&db, 1);
    db.save_recovery_record(&recovery_record(3)).unwrap();
    for f in ["roalt.db", "roalt.db-wal"] {
        let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
        assert!(!bytes.windows(old.len()).any(|w| w == old.as_slice()), "old wrap left in {f}");
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn one_main_account_listed_first() {
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (add(&db, 1), add(&db, 2));
    let main = |v| AccountPatch { main: Some(v), ..Default::default() };
    let mains = |db: &Db| db.accounts().unwrap().iter().filter(|x| x.main).map(|x| x.id).collect::<Vec<_>>();
    db.update_account(a, &main(true)).unwrap();
    db.update_account(b, &main(true)).unwrap();
    assert_eq!(mains(&db), [b]);
    assert_eq!(db.accounts().unwrap()[0].id, b, "the MAIN is listed first");
    db.update_account(b, &main(false)).unwrap();
    assert!(mains(&db).is_empty());
}

#[test]
fn pinned_accounts_list_after_main_and_before_the_rest() {
    let db = Db::open_in_memory().unwrap();
    let (a, b, c, d) = (add(&db, 1), add(&db, 2), add(&db, 3), add(&db, 4));
    let patch = |main: Option<bool>, pinned: Option<bool>| AccountPatch { main, pinned, ..Default::default() };
    let order = |db: &Db| db.accounts().unwrap().iter().map(|x| x.id).collect::<Vec<_>>();
    assert_eq!(order(&db), [a, b, c, d], "nothing pinned: the user's order");
    assert!(db.accounts().unwrap().iter().all(|x| !x.pinned), "new accounts aren't pinned");
    db.update_account(c, &patch(None, Some(true))).unwrap();
    db.update_account(b, &patch(None, Some(true))).unwrap();
    assert_eq!(order(&db), [b, c, a, d], "pinned first, each group of accounts keeping the user's order");
    db.update_account(d, &patch(Some(true), None)).unwrap();
    assert_eq!(order(&db), [d, b, c, a], "MAIN still comes before the pinned");
    db.update_account(b, &patch(None, Some(false))).unwrap();
    assert_eq!(order(&db), [d, c, a, b], "unpinned: back among the rest in the user's order");
    assert!(db.account(c).unwrap().pinned && !db.account(b).unwrap().pinned);
}

#[test]
fn ban_and_cookie_age_are_kept_per_account() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    let a = db.account(id).unwrap();
    assert!(a.ban.is_none(), "new accounts aren't banned");
    assert_eq!(a.cookie_at, a.created_at, "a cookie is as old as the account until it rotates");

    let ban = AccountBan { reason: "Harassment".into(), ends_at: Some(1_796_724_000_000) };
    db.set_ban(id, Some(&ban)).unwrap();
    assert_eq!(db.account(id).unwrap().ban, Some(ban));
    let forever = AccountBan { reason: "Scamming".into(), ends_at: None };
    db.set_ban(id, Some(&forever)).unwrap();
    assert_eq!(db.account(id).unwrap().ban, Some(forever), "a permanent ban has no end");
    db.set_ban(id, None).unwrap();
    assert!(db.account(id).unwrap().ban.is_none());
    assert!(matches!(db.set_ban(9999, None), Err(AppError::NotFound)));

    db.set_cookie(id, b"new").unwrap();
    assert!(db.account(id).unwrap().cookie_at >= a.created_at, "a new cookie restarts its age");
}

#[test]
fn signing_in_again_restarts_the_cookie_age() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    db.conn().execute("UPDATE accounts SET cookie_at = 1000 WHERE id = ?1", [id]).unwrap();
    add(&db, 1);
    assert!(db.account(id).unwrap().cookie_at > 1000, "a new cookie is new");
}

#[test]
fn upsert_updates_and_keeps_user_details() {
    let db = Db::open_in_memory().unwrap();
    let other = add(&db, 1);
    let id = add(&db, 2);
    let (g1, g2) = (group(&db, "Alts"), group(&db, "Main"));
    let p = AccountPatch {
        alias: Some(" farm ".into()),
        notes: Some("n".into()),
        color: Some("#A1B2C3".into()),
        favourite: Some(true),
        group_ids: Some(vec![g2, g1]),
        allow_disconnect: Some(true),
        launch_args: Some(" --fast ".into()),
        discord_muted: Some(true),
        fps_cap: None,
        full_quality: None,
        main: None,
        pinned: None,
        custom_flags: None,
    };

    db.update_account(id, &p).unwrap();
    db.reorder_accounts(&[id, other]).unwrap();

    let new = NewAccount {
        user_id: 2,
        username: "renamed",
        display_name: "Shown",
        cookie: b"new",
        status: AccountStatus::Valid,
        checked_at: Some(5),
    };
    assert_eq!(db.upsert_account(&new).unwrap(), id);
    let a = db.account(id).unwrap();
    assert_eq!((a.username.as_str(), a.display_name.as_str()), ("renamed", "Shown"));
    assert_eq!((a.status, a.status_checked_at), (AccountStatus::Valid, Some(5)));
    assert_eq!((a.alias.as_str(), a.notes.as_str()), ("farm", "n"));
    assert_eq!(a.color.as_deref(), Some("#a1b2c3"));
    assert!(a.favourite && a.allow_disconnect && a.discord_muted);
    assert_eq!(a.launch_args.as_deref(), Some("--fast"));
    assert_eq!(a.group_ids, vec![g1, g2]);
    assert_eq!(a.sort_order, 0);
    assert_eq!(db.account_cookie(id).unwrap(), (2, b"new".to_vec()));
    assert_eq!(db.account_id_for_user(2).unwrap(), Some(id));
    assert_eq!(db.account_id_for_user(99).unwrap(), None);
    assert_eq!(db.accounts().unwrap().len(), 2);
}

fn import_account(user_id: i64, replaces: bool, groups: &[&str]) -> ImportAccount {
    ImportAccount {
        user_id,
        username: format!("imported{user_id}"),
        display_name: format!("Imported {user_id}"),
        cookie: format!("cookie-{user_id}").into_bytes(),
        replaces,
        meta: AccountMeta { alias: format!("alias{user_id}"), notes: String::new(), color: None, favourite: false },
        password: Some(b"pw-blob".to_vec()),
        groups: groups.iter().map(|g| g.to_string()).collect(),
        patch: None,
        main: false,
    }
}

/// Everything a backup import can touch, to compare before and after.
fn snapshot(db: &Db) -> String {
    let accounts: Vec<_> = db.accounts().unwrap().into_iter().map(|a| (a.id, a.user_id, a.username, a.alias, a.group_ids, a.main)).collect();
    let cookies: Vec<_> = accounts.iter().map(|a| db.account_cookie(a.0).unwrap()).collect();
    let passwords: Vec<_> = accounts.iter().map(|a| db.account_password(a.0).unwrap()).collect();
    let groups: Vec<_> = db.groups().unwrap().into_iter().map(|g| (g.id, g.name)).collect();
    let favourites: Vec<_> = db.favourites().unwrap().into_iter().map(|f| (f.id, f.name, f.account_ids)).collect();
    format!("{accounts:?}|{cookies:?}|{passwords:?}|{groups:?}|{favourites:?}")
}

#[test]
fn import_that_fails_halfway_changes_nothing() {
    let db = Db::open_in_memory().unwrap();
    let main = add(&db, 1);
    db.update_account(main, &AccountPatch { main: Some(true), ..Default::default() }).unwrap();
    group(&db, "farm");
    db.save_favourite(None, "kept", b"t", &[main], false).unwrap();
    let before = snapshot(&db);
    // Valid entries first (a new account, an update of the stored one, a new group, MAIN and a
    // favourite), then one storage refuses: a 41-character group name.
    let mut update = import_account(1, true, &["farm", "new group"]);
    update.main = true;
    let accounts = [import_account(2, false, &["farm"]), update, import_account(3, false, &[&"x".repeat(41)])];
    let favourites = [ImportFavourite { name: "added".into(), target: b"t".to_vec(), user_ids: vec![2], in_tray: true }];
    let groups = [("backup group".to_string(), Some("#a1b2c3".to_string()))];
    assert!(matches!(db.import_backup(&groups, &accounts, &favourites), Err(AppError::Invalid(_))));
    assert_eq!(snapshot(&db), before, "nothing of the import stays");
    // The same import without the bad entry goes through, so the rollback wasn't a broken database.
    assert!(db.import_backup(&groups, &accounts[..2], &favourites).is_ok());
    assert_ne!(snapshot(&db), before);
}

#[test]
fn a_backup_never_takes_main_from_this_pcs_main() {
    let db = Db::open_in_memory().unwrap();
    let main = add(&db, 9);
    db.update_account(main, &AccountPatch { main: Some(true), ..Default::default() }).unwrap();
    // Another PC's backup whose MAIN is an account this PC doesn't have, and one it does.
    let mut theirs = import_account(2, false, &[]);
    theirs.main = true;
    let mut stored = import_account(3, false, &[]);
    stored.main = true;
    add(&db, 3);
    stored.replaces = true;
    db.import_backup(&[], &[theirs, stored], &[]).unwrap();
    let mains: Vec<_> = db.accounts().unwrap().into_iter().filter(|a| a.main).map(|a| a.user_id).collect();
    assert_eq!(mains, vec![9], "this PC's MAIN stays");
    // A PC without a MAIN gets the backup's.
    let fresh = Db::open_in_memory().unwrap();
    let mut restored = import_account(2, false, &[]);
    restored.main = true;
    fresh.import_backup(&[], &[import_account(1, false, &[]), restored], &[]).unwrap();
    let mains: Vec<_> = fresh.accounts().unwrap().into_iter().filter(|a| a.main).map(|a| a.user_id).collect();
    assert_eq!(mains, vec![2], "restored onto a PC without a MAIN");
}

#[test]
fn restored_accounts_start_not_checked() {
    let db = Db::open_in_memory().unwrap();
    let one = add(&db, 1);
    db.set_status(one, AccountStatus::Valid, 5, None, None).unwrap();
    db.import_backup(&[], &[import_account(1, true, &[]), import_account(2, false, &[])], &[]).unwrap();
    // A new PC has never checked these: "Not checked" with Check sign-in, never "Ready".
    for id in [one, db.account_id_for_user(2).unwrap().unwrap()] {
        let a = db.account(id).unwrap();
        assert_eq!((a.status, a.status_checked_at), (AccountStatus::Unknown, None), "account {id}");
    }
}

#[test]
fn import_adds_updates_and_skips_without_overwriting() {
    let db = Db::open_in_memory().unwrap();
    let (one, three) = (add(&db, 1), add(&db, 3));
    let main = add(&db, 9);
    db.update_account(main, &AccountPatch { main: Some(true), ..Default::default() }).unwrap();
    db.save_favourite(None, "same name", b"old", &[one], false).unwrap();
    let accounts = [
        // Stored, cookie proven at the check: replaced.
        import_account(1, true, &["farm"]),
        // New.
        import_account(2, false, &[]),
        // Planned as new, but stored since the check: skipped, its cookie kept.
        import_account(3, false, &[]),
    ];
    let favourites = [
        ImportFavourite { name: "same name".into(), target: b"new".to_vec(), user_ids: vec![2], in_tray: true },
        ImportFavourite { name: "fresh".into(), target: b"t".to_vec(), user_ids: vec![2, 404], in_tray: false },
    ];
    let n = db.import_backup(&[], &accounts, &favourites).unwrap();
    assert_eq!(n, ImportCounts { added: 1, updated: 1, skipped: 1 });
    assert_eq!(db.account_cookie(one).unwrap(), (1, b"cookie-1".to_vec()));
    assert_eq!(db.account_password(one).unwrap(), Some((1, b"pw-blob".to_vec())));
    assert_eq!(db.account(one).unwrap().alias, "alias1");
    assert_eq!(db.account_cookie(three).unwrap(), (3, b"blob".to_vec()), "never overwritten");
    assert_eq!(db.account_password(three).unwrap(), None);
    let two = db.account_id_for_user(2).unwrap().unwrap();
    assert_eq!(db.account(two).unwrap().group_ids.len(), 0);
    assert!(db.account(main).unwrap().main, "a backup without MAIN doesn't unmark this PC's");
    let favs = db.favourites().unwrap();
    assert_eq!(favs.len(), 2, "an existing name isn't added again");
    assert_eq!(favs.iter().find(|f| f.name == "same name").unwrap().target, b"old");
    assert_eq!(favs.iter().find(|f| f.name == "fresh").unwrap().account_ids, [two], "unknown users are left out");
}

#[test]
fn a_signup_save_never_overwrites_a_stored_account() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 7);
    let new = NewAccount { user_id: 7, username: "other", display_name: "other", cookie: b"new", status: AccountStatus::Valid, checked_at: None };
    assert_eq!(db.insert_new_account(&new, b"pw").unwrap(), None);
    assert_eq!(db.account_cookie(id).unwrap(), (7, b"blob".to_vec()));
    assert_eq!(db.account_password(id).unwrap(), None);
    let fresh = NewAccount { user_id: 8, ..new };
    let id8 = db.insert_new_account(&fresh, b"pw").unwrap().unwrap();
    assert_eq!(db.account_password(id8).unwrap(), Some((8, b"pw".to_vec())));
}

#[test]
fn new_accounts_go_last() {
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (add(&db, 1), add(&db, 2));
    db.reorder_accounts(&[b, a]).unwrap();
    let c = add(&db, 3);
    assert_eq!(order(&db), vec![b, a, c]);
    assert_eq!(db.account(c).unwrap().sort_order, 2);
}

#[test]
fn reorder_with_partial_list() {
    let db = Db::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=4).map(|u| add(&db, u)).collect();
    db.reorder_accounts(&[ids[2], 999, ids[0], ids[2]]).unwrap();
    assert_eq!(order(&db), vec![ids[2], ids[0], ids[1], ids[3]]);
    let sorts: Vec<i64> = db.accounts().unwrap().iter().map(|a| a.sort_order).collect();
    assert_eq!(sorts, vec![0, 1, 2, 3]);
}

#[test]
fn remove_cascades_groups() {
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (add(&db, 1), add(&db, 2));
    let g = group(&db, "G");
    db.set_account_groups(a, &[g]).unwrap();
    db.set_account_groups(b, &[g]).unwrap();
    let (ua, ub) = (db.account(a).unwrap().user_id, db.account(b).unwrap().user_id);
    for k in [format!("info:{ua}"), format!("headshot:{ua}"), format!("value:{ua}"), format!("info:{ub}")] {
        db.cache_put(&k, "{}", 1).unwrap();
    }
    db.remove_accounts(&[a, 404]).unwrap();
    for k in [format!("info:{ua}"), format!("headshot:{ua}"), format!("value:{ua}")] {
        assert_eq!(db.cache_get(&k, i64::MAX / 2, 1).unwrap(), None, "{k}");
    }
    assert!(db.cache_get(&format!("info:{ub}"), i64::MAX / 2, 1).unwrap().is_some());
    assert_eq!(order(&db), vec![b]);
    let links: i64 = db.conn().query_row("SELECT COUNT(*) FROM account_groups", [], |r| r.get(0)).unwrap();
    assert_eq!(links, 1);
    db.remove_group(g).unwrap();
    assert!(db.account(b).unwrap().group_ids.is_empty());
    assert!(matches!(db.account(a), Err(AppError::NotFound)));
}

#[test]
fn update_account_validates() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    assert!(is_invalid(db.update_account(id, &patch(|p| p.color = Some("red".into())))));
    assert!(is_invalid(db.update_account(id, &patch(|p| p.color = Some("#12345g".into())))));
    assert!(is_invalid(db.update_account(id, &patch(|p| p.alias = Some("x".repeat(65))))));
    assert!(is_invalid(db.update_account(id, &patch(|p| p.notes = Some("x".repeat(2001))))));
    assert!(is_invalid(db.update_account(id, &patch(|p| p.group_ids = Some(vec![77])))));
    let err = db.update_account(id, &patch(|p| p.color = Some("red".into()))).unwrap_err();
    assert_eq!(err.to_string(), "Colour must look like #a1b2c3.");
    assert!(matches!(db.update_account(404, &AccountPatch::default()), Err(AppError::NotFound)));

    // A rejected patch writes nothing, even the valid fields in it.
    let mixed = AccountPatch { alias: Some("kept?".into()), group_ids: Some(vec![77]), ..Default::default() };
    assert!(is_invalid(db.update_account(id, &mixed)));
    assert_eq!(db.account(id).unwrap().alias, "");

    db.update_account(id, &patch(|p| p.alias = Some("é".repeat(64)))).unwrap();
    db.update_account(id, &patch(|p| p.color = Some("#00ff00".into()))).unwrap();
    assert_eq!(db.account(id).unwrap().color.as_deref(), Some("#00ff00"));
    db.update_account(id, &patch(|p| p.color = Some(String::new()))).unwrap();
    let a = db.account(id).unwrap();
    assert_eq!(a.color, None);
    assert_eq!(a.alias.chars().count(), 64);
}

#[test]
fn groups_unique_and_rename() {
    let db = Db::open_in_memory().unwrap();
    let input = |id: Option<i64>, name: &str, color: Option<&str>| GroupInput {
        id,
        name: name.into(),
        color: color.map(Into::into),
    };
    let g = db.save_group(&input(None, "  PvP ", Some("#ABCDEF"))).unwrap();
    assert_eq!((g.name.as_str(), g.color.as_deref(), g.sort_order), ("PvP", Some("#abcdef"), 0));
    assert!(is_invalid(db.save_group(&input(None, "pvp", None))));
    assert!(is_invalid(db.save_group(&input(None, "   ", None))));
    assert!(is_invalid(db.save_group(&input(None, &"x".repeat(41), None))));
    assert!(is_invalid(db.save_group(&input(None, "x", Some("#fff")))));

    let other = group(&db, "Farm");
    let renamed = db.save_group(&input(Some(g.id), "PVP", None)).unwrap();
    assert_eq!((renamed.id, renamed.name.as_str(), renamed.color), (g.id, "PVP", None));
    assert!(is_invalid(db.save_group(&input(Some(other), "pvp", None))));
    assert!(matches!(db.save_group(&input(Some(404), "New", None)), Err(AppError::NotFound)));
    let names: Vec<String> = db.groups().unwrap().into_iter().map(|g| g.name).collect();
    assert_eq!(names, vec!["PVP", "Farm"]);
}

#[test]
fn group_by_name_or_create_is_idempotent() {
    let db = Db::open_in_memory().unwrap();
    let a = db.group_by_name_or_create("Alts", Some("#123456")).unwrap();
    assert_eq!(db.group_by_name_or_create(" alts ", None).unwrap(), a);
    assert_eq!(db.groups().unwrap().len(), 1);
    assert_ne!(db.group_by_name_or_create("Mains", None).unwrap(), a);
}

#[test]
fn stored_settings_with_park_minimized_still_load() {
    let db = Db::open_in_memory().unwrap();
    db.save_settings(&Settings { auto_lock_minutes: 3, ..Settings::default() }).unwrap();
    db.conn().execute("UPDATE settings SET value = json_set(value, '$.parkMinimized', 1) WHERE key = 'settings'", []).unwrap();
    let raw: String = db.conn().query_row("SELECT value FROM settings WHERE key = 'settings'", [], |r| r.get(0)).unwrap();
    assert!(raw.contains("parkMinimized"));
    assert_eq!(db.settings().unwrap().auto_lock_minutes, 3);
}

#[test]
fn settings_default_and_round_trip() {
    let db = Db::open_in_memory().unwrap();
    // A new profile stores update checks and automatic installation on; the rest is the default.
    assert_eq!(db.settings().unwrap(), Settings { self_update: true, auto_install: true, ..Settings::default() });
    assert!(!db.settings().unwrap().hide_usernames, "usernames show by default");
    let s = Settings { auto_lock_minutes: 3, clipboard_clear_seconds: 9, hide_usernames: true, ..Settings::default() };
    db.save_settings(&s).unwrap();
    db.save_settings(&s).unwrap();
    assert_eq!(db.settings().unwrap(), s);
    db.conn().execute("UPDATE settings SET value = 'nope' WHERE key = 'settings'", []).unwrap();
    assert_eq!(db.settings().unwrap(), Settings::default());
    // Settings saved before the web dashboard was removed still load.
    let old = r#"{"autoLockMinutes":3,"remote":{"enabled":true}}"#;
    db.conn().execute("UPDATE settings SET value = ?1 WHERE key = 'settings'", [old]).unwrap();
    assert_eq!(db.settings().unwrap().auto_lock_minutes, 3);

    // The guard goes off once for settings saved with it on; later choices stay.
    let on = Settings { allow_public_networks: false, ..Settings::default() };
    let db2 = Db::open_in_memory().unwrap();
    db2.set_setting_value(PUBLIC_GUARD_OFF_ONCE, None).unwrap();
    db2.save_settings(&on).unwrap();
    db2.public_guard_off_once().unwrap();
    assert!(db2.settings().unwrap().allow_public_networks, "off once");
    db2.save_settings(&on).unwrap();
    db2.public_guard_off_once().unwrap();
    assert!(!db2.settings().unwrap().allow_public_networks, "the user's later choice stays");
    assert!(Settings::default().allow_public_networks);

    // The background's cover comes down once, and a later choice stays.
    let heavy = Settings { background_dim: 90, ..Settings::default() };
    db2.set_setting_value(BACKGROUND_COVER_ONCE, None).unwrap();
    db2.save_settings(&heavy).unwrap();
    db2.background_cover_once().unwrap();
    assert_eq!(db2.settings().unwrap().background_dim, Settings::default().background_dim);
    db2.save_settings(&heavy).unwrap();
    db2.background_cover_once().unwrap();
    assert_eq!(db2.settings().unwrap().background_dim, 90, "the user's later choice stays");

    // Values kept beside the settings leave them alone.
    assert_eq!(db.setting_value("discord_webhook").unwrap(), None);
    db.set_setting_value("discord_webhook", Some("00ff")).unwrap();
    db.save_settings(&s).unwrap();
    assert_eq!((db.setting_value("discord_webhook").unwrap().as_deref(), db.settings().unwrap()), (Some("00ff"), s));
    db.set_setting_value("discord_webhook", None).unwrap();
    assert_eq!(db.setting_value("discord_webhook").unwrap(), None);
}

#[test]
fn server_history_keeps_the_newest_per_account() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    let visit = |job: &str, at| ServerVisit { place_id: 7, job_id: job.into(), private: false, joined_at: at };
    db.add_server(id, &visit("a", 1)).unwrap();
    db.add_server(id, &visit("a", 2)).unwrap();
    assert_eq!(db.servers(id).unwrap().len(), 1, "the same server again isn't a new visit");
    for i in 0..MAX_SERVERS + 5 {
        db.add_server(id, &visit(&format!("job{i}"), i)).unwrap();
    }
    let all = db.servers(id).unwrap();
    assert_eq!(all.len() as i64, MAX_SERVERS);
    assert_eq!(all[0].job_id, format!("job{}", MAX_SERVERS + 4), "newest first");
}

#[test]
fn full_quality_is_kept() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    assert!(!db.account(id).unwrap().full_quality);
    db.update_account(id, &patch(|p| p.full_quality = Some(true))).unwrap();
    assert!(db.account(id).unwrap().full_quality);
    assert_eq!(db.full_quality_accounts().unwrap(), [id]);
}

#[test]
fn playtime_adds_up_and_goes_with_its_account() {
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (add(&db, 1), add(&db, 2));
    db.add_playtime(&[(a, 7, 1_000), (b, 7, 500)], 10).unwrap();
    db.add_playtime(&[(a, 7, 2_000), (a, 9, 300), (9_999, 7, 1)], 20).unwrap();
    let rows = db.playtime().unwrap();
    let row = |acc, place| rows.iter().find(|r| r.account_id == acc && r.place_id == place).map(|r| (r.ms, r.last_played));
    assert_eq!(row(a, 7), Some((3_000, 20)), "added up, last played moves on");
    assert_eq!((row(b, 7), row(a, 9)), (Some((500, 10)), Some((300, 20))));
    assert_eq!(rows.len(), 3, "a removed account's time is skipped");
    assert_eq!(rows[0].ms, 3_000, "most played first");
    db.remove_accounts(&[a]).unwrap();
    assert!(db.playtime().unwrap().iter().all(|r| r.account_id == b), "goes with its account");
}

#[test]
fn custom_flags_are_kept() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    assert!(db.account(id).unwrap().custom_flags.is_empty());
    let flags: std::collections::BTreeMap<String, String> = [("FIntDebugForceMSAASamples".into(), "2".into())].into();
    db.update_account(id, &AccountPatch { custom_flags: Some(flags.clone()), ..Default::default() }).unwrap();
    assert_eq!(db.account(id).unwrap().custom_flags, flags);
    db.update_account(id, &patch(|p| p.custom_flags = Some(Default::default()))).unwrap();
    assert!(db.account(id).unwrap().custom_flags.is_empty());
}

#[test]
fn account_options_and_crashes() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    let a = db.account(id).unwrap();
    assert_eq!((a.allow_disconnect, a.launch_args), (false, None));
    db.update_account(id, &patch(|p| p.launch_args = Some("-x".into()))).unwrap();
    db.update_account(id, &patch(|p| p.launch_args = Some("  ".into()))).unwrap();
    assert_eq!(db.account(id).unwrap().launch_args, None);
    db.update_account(id, &patch(|p| p.fps_cap = Some(15))).unwrap();
    assert_eq!(db.account(id).unwrap().fps_cap, Some(15));
    db.update_account(id, &patch(|p| p.fps_cap = Some(0))).unwrap();
    assert_eq!(db.account(id).unwrap().fps_cap, None);


    let log = r"C:\logs\x.log";
    for n in 0..205 {
        db.add_crash(&NewCrash {
            instance_id: "i",
            account_id: id,
            kind: if n % 2 == 0 { CrashKind::Hang } else { CrashKind::Disconnect },
            at: n,
            uptime_ms: 5,
            reason: Some("Reason: 267"),
            place_id: None,
            log_path: (n == 204).then_some(log),
        })
        .unwrap();
    }
    let list = db.crashes().unwrap();
    assert_eq!(list.len(), 200);
    assert_eq!((list[0].at, list[0].kind, list[0].has_log), (204, CrashKind::Hang, true));
    assert_eq!((list[1].kind, list[1].has_log, list[199].at), (CrashKind::Disconnect, false, 5));
    assert_eq!(db.crash_log(list[0].id).unwrap(), log);
    assert!(matches!(db.crash_log(list[1].id), Err(AppError::NotFound)));
    // They go with the account.
    db.remove_accounts(&[id]).unwrap();
    assert!(db.crashes().unwrap().is_empty());
}

#[test]
fn tracked_clients_are_replaced_wholesale() {
    let db = Db::open_in_memory().unwrap();
    assert!(db.tracked().unwrap().is_empty());
    let row = |id: &str| (id.to_owned(), format!("{{\"id\":\"{id}\"}}"));
    db.save_tracked(&[row("a"), row("b")]).unwrap();
    let mut got = db.tracked().unwrap();
    got.sort();
    assert_eq!(got, [row("a").1, row("b").1]);
    // "a" ended.
    db.save_tracked(&[row("b")]).unwrap();
    assert_eq!(db.tracked().unwrap(), [row("b").1]);
    db.save_tracked(&[]).unwrap();
    assert!(db.tracked().unwrap().is_empty());
}

/// Audit 2026-11-16: two favourites with one name in a backup were both added.
#[test]
fn audit_a_backup_adds_each_favourite_name_once() {
    let db = Db::open_in_memory().unwrap();
    let fav = |t: &[u8]| ImportFavourite { name: "Sky".into(), target: t.to_vec(), user_ids: vec![], in_tray: false };
    db.import_backup(&[], &[], &[fav(b"t1"), fav(b"t2")]).unwrap();
    assert_eq!(db.favourites().unwrap().len(), 1);
    db.import_backup(&[], &[], &[fav(b"t3")]).unwrap();
    assert_eq!(db.favourites().unwrap().len(), 1, "already here: positive control for the name check");
}

#[test]
fn favourites_crud_and_order() {
    let db = Db::open_in_memory().unwrap();
    let a = db.save_favourite(None, " Sky ", b"t1", &[1, 2], true).unwrap();
    let b = db.save_favourite(None, "VIP", b"t2", &[], false).unwrap();
    assert!(matches!(db.save_favourite(None, "  ", b"x", &[], true), Err(AppError::Invalid(_))));
    assert!(matches!(db.save_favourite(Some(999), "x", b"x", &[], true), Err(AppError::NotFound)));
    let list = db.favourites().unwrap();
    assert_eq!(list.iter().map(|f| (f.id, f.name.as_str())).collect::<Vec<_>>(), vec![(a, "Sky"), (b, "VIP")]);
    assert_eq!((list[0].account_ids.clone(), list[0].in_tray, list[0].target.clone()), (vec![1, 2], true, b"t1".to_vec()));
    db.save_favourite(Some(a), "Sky 2", b"t3", &[3], false).unwrap();
    db.reorder_favourites(&[b]).unwrap();
    db.touch_favourite(a, 42).unwrap();
    let list = db.favourites().unwrap();
    assert_eq!(list.iter().map(|f| f.id).collect::<Vec<_>>(), vec![b, a]);
    assert_eq!((list[1].name.as_str(), list[1].last_used_at), ("Sky 2", Some(42)));
    db.remove_favourite(b).unwrap();
    assert_eq!(db.favourites().unwrap().len(), 1);
}

#[test]
fn vault_record_round_trip() {
    let db = Db::open_in_memory().unwrap();
    let dpapi = VaultRecord { mode: VaultMode::Dpapi, wrapped_key: vec![1, 2, 3], kdf: None };
    db.save_vault_record(&dpapi).unwrap();
    assert_eq!(db.vault_record().unwrap(), Some(dpapi));

    let master = VaultRecord {
        mode: VaultMode::Master,
        wrapped_key: vec![9; 40],
        kdf: Some(Kdf { salt: vec![7; 16], m_kib: 65536, t: 3, p: 4 }),
    };
    db.save_vault_record(&master).unwrap();
    assert_eq!(db.vault_record().unwrap(), Some(master));
    let rows: i64 = db.conn().query_row("SELECT COUNT(*) FROM vault", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);

    let back = VaultRecord { mode: VaultMode::Dpapi, wrapped_key: vec![4], kdf: None };
    db.save_vault_record(&back).unwrap();
    let salt: Option<Vec<u8>> = db.conn().query_row("SELECT kdf_salt FROM vault", [], |r| r.get(0)).unwrap();
    assert_eq!(salt, None);
    assert_eq!(db.vault_record().unwrap(), Some(back));
}

#[test]
fn cookie_and_status() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 42);
    assert_eq!(db.account_cookie(id).unwrap(), (42, b"blob".to_vec()));
    db.set_cookie(id, b"rotated").unwrap();
    assert_eq!(db.account_cookie(id).unwrap().1, b"rotated".to_vec());

    db.set_status(id, AccountStatus::Invalid, 10, None, None).unwrap();
    let a = db.account(id).unwrap();
    assert_eq!((a.status, a.status_checked_at, a.username.as_str()), (AccountStatus::Invalid, Some(10), "user42"));
    db.set_status(id, AccountStatus::Valid, 11, Some("new"), Some("New")).unwrap();
    let a = db.account(id).unwrap();
    assert_eq!((a.status, a.username.as_str(), a.display_name.as_str()), (AccountStatus::Valid, "new", "New"));

    assert!(matches!(db.account_cookie(404), Err(AppError::NotFound)));
    assert!(matches!(db.set_cookie(404, b"x"), Err(AppError::NotFound)));
    assert!(matches!(db.set_status(404, AccountStatus::Valid, 1, None, None), Err(AppError::NotFound)));
}

#[test]
fn set_meta_and_groups_for_import() {
    let db = Db::open_in_memory().unwrap();
    let id = add(&db, 1);
    let meta = AccountMeta { alias: "a".into(), notes: "b".into(), color: Some("#000000".into()), favourite: true };
    db.set_meta(id, &meta).unwrap();
    let g = db.group_by_name_or_create("G", None).unwrap();
    db.set_account_groups(id, &[g, g]).unwrap();
    let a = db.account(id).unwrap();
    assert_eq!((a.alias.as_str(), a.notes.as_str(), a.color.as_deref(), a.favourite), ("a", "b", Some("#000000"), true));
    assert_eq!(a.group_ids, vec![g]);
    db.set_account_groups(id, &[]).unwrap();
    assert!(db.account(id).unwrap().group_ids.is_empty());
    assert!(matches!(db.set_meta(404, &meta), Err(AppError::NotFound)));
    assert!(matches!(db.set_account_groups(404, &[g]), Err(AppError::NotFound)));
}
