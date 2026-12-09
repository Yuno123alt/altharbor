//! The IPC surface. Each command validates input, calls the modules and emits change events.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::error::{AppError, Result};
use crate::model::*;
use crate::storage::{AccountMeta, NewAccount};
use crate::vault::backup::{self, BackupAccount, BackupGroup, BackupPayload};
use crate::vault::{Secret, cookie_aad};
use crate::roblox_api::types::{AuthenticatedUser, GameDetails, Holding, UserPresence};
use crate::{App, webview};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub(crate) fn accounts_changed(app: &AppHandle) {
    if let Ok(accounts) = app.state::<App>().db.accounts() {
        crate::diagnostics::set_accounts(&accounts);
    }
    let _ = app.emit("accounts://changed", ());
}

mod accounts;
mod backups;
mod befriend;
mod instances;
mod launch;
mod servers;
mod settings;
mod vault;

pub use accounts::*;
pub use backups::*;
pub use befriend::*;
pub use instances::*;
pub use launch::*;
pub use servers::*;
pub use settings::*;
pub use vault::*;

/// All command sources as one text, for the tests that read them.
#[cfg(test)]
pub(crate) const SOURCE: &str = concat!(
    include_str!("mod.rs"),
    include_str!("accounts.rs"),
    include_str!("backups.rs"),
    include_str!("instances.rs"),
    include_str!("launch.rs"),
    include_str!("servers.rs"),
    include_str!("settings.rs"),
    include_str!("vault.rs"),
);

#[cfg(test)]
mod tests {
    #[test]
    fn an_unreadable_account_stops_the_export_and_is_named() {
        use crate::error::AppError;
        let e = super::backups::unreadable_for_export(AppError::Crypto, "fixture_alt");
        assert!(matches!(&e, AppError::Invalid(m) if m.starts_with("Nothing was exported") && m.contains("@fixture_alt")));
        // A locked vault is not an unreadable account.
        assert!(matches!(super::backups::unreadable_for_export(AppError::Locked, "fixture_alt"), AppError::Locked));
    }

    /// A synthetic backup: one fake account in `group`, and one favourite named `favourite`.
    fn backup(group: &str, favourite: &str) -> crate::vault::backup::BackupPayload {
        serde_json::from_value(serde_json::json!({
            "version": 1, "exportedAt": 0,
            "accounts": [{ "userId": 42, "username": "fake_alt", "displayName": "Fake", "alias": "", "notes": "", "color": null,
                           "favourite": false, "sortOrder": 0, "groups": [group], "cookie": "fake" }],
            "groups": [{ "name": group, "color": null, "sortOrder": 0 }],
            "favourites": [{ "name": favourite, "target": { "kind": "place", "placeId": 1 }, "userIds": [42], "inTray": false }],
        }))
        .unwrap()
    }

    #[test]
    fn a_backup_storage_would_refuse_is_refused_before_anything_runs() {
        use super::backups::check_backup;
        assert!(check_backup(&backup("farm", "Daily")).is_ok());
        let long_group = check_backup(&backup(&"g".repeat(41), "Daily")).unwrap_err().to_string();
        assert!(long_group.contains("Nothing was imported") && long_group.contains("40"), "{long_group}");
        assert!(check_backup(&backup(" ", "Daily")).is_err(), "blank group");
        let long_fav = check_backup(&backup("farm", &"f".repeat(61))).unwrap_err().to_string();
        assert!(long_fav.contains("Nothing was imported") && long_fav.contains("60"), "{long_fav}");
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        let path = std::env::temp_dir().join(format!("roalt-tail-{}.log", uuid::Uuid::new_v4()));
        assert!(crate::commands::tail(&path, 5).unwrap().is_empty());
        std::fs::write(&path, "a\nb\nc\nd\n").unwrap();
        assert_eq!(crate::commands::tail(&path, 2).unwrap(), ["c", "d"]);
        assert_eq!(crate::commands::tail(&path, 10).unwrap(), ["a", "b", "c", "d"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn recovery_file_holds_only_a_code() {
        assert!(super::vault::recovery_file_text("abc def 234").unwrap().contains("ABC-DEF-234"));
        for other in ["", "ABC-DEF-23", "ABC-DEF-230", "cookie=_|WARNING:-DO-NOT-SHARE", "ABC-DEF-234\nand more"] {
            assert!(matches!(super::vault::recovery_file_text(other), Err(crate::error::AppError::Invalid(_))), "{other:?}");
        }
    }

    use super::{GameDetails, GameInfo, find_cookies, game_info_of, is_image, normalize_cookie, ram_accounts, shutdown_secs};

    #[test]
    fn servers_estimate_rounds_up_and_needs_a_size() {
        use super::servers::servers_estimate;
        assert_eq!(servers_estimate(0, 12), Some(0));
        assert_eq!(servers_estimate(1, 12), Some(1));
        assert_eq!(servers_estimate(24, 12), Some(2));
        assert_eq!(servers_estimate(25, 12), Some(3));
        assert_eq!(servers_estimate(25, 0), None);
        assert_eq!(servers_estimate(-3, 12), Some(0));
    }

    #[test]
    fn value_of_adds_copies_and_falls_back_to_rap() {
        use super::{Holdings, TOP_ITEMS, value_of};
        use crate::model::RolimonsItem;
        use crate::roblox_api::types::Holding;
        let hold = |asset_id, copies, rap| Holding { asset_id, name: format!("item {asset_id}"), copies, rap };
        let held = Holdings { fetched_at: 5, partial: false, items: vec![hold(1, 2, 100), hold(2, 1, 1_000), hold(3, 1, 50)] };

        let v = value_of(&held, None);
        assert_eq!((v.count, v.rap, v.value, v.fetched_at, v.partial), (4, 1_250, None, 5, false), "RAP of every copy; no value without Rolimons");
        assert_eq!(v.top.iter().map(|i| i.asset_id).collect::<Vec<_>>(), [2, 1, 3], "by worth each");

        let roli = |value| RolimonsItem { value, demand: Some(2), trend: None, projected: false, hyped: false, rare: false, acronym: None };
        // Item 1 valued above its RAP, item 2 not valued (its RAP counts), item 3 unknown to Rolimons.
        let list = std::collections::HashMap::from([(1, roli(Some(900))), (2, roli(None))]);
        let v = value_of(&held, Some(&list));
        assert_eq!(v.value, Some(2 * 900 + 1_000 + 50));
        assert_eq!(v.rap, 1_250, "RAP stays Roblox's");
        assert_eq!(v.top.iter().map(|i| i.asset_id).collect::<Vec<_>>(), [2, 1, 3]);
        assert!(v.top[2].rolimons.is_none() && v.top[1].rolimons.as_ref().is_some_and(|r| r.value == Some(900)));

        let many = Holdings { fetched_at: 0, partial: true, items: (1..=15).map(|i| hold(i, 1, i * 10)).collect() };
        let v = value_of(&many, None);
        assert_eq!((v.top.len(), v.top[0].asset_id, v.count, v.partial), (TOP_ITEMS, 15, 15, true));
        assert!(!crate::model::Settings::default().rolimons_values, "Rolimons is off until turned on");
    }

    #[test]
    fn knows_images_by_their_bytes() {
        assert!(is_image(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0]));
        assert!(is_image(&[0xff, 0xd8, 0xff, 0xe0]));
        assert!(is_image(b"GIF89a"));
        assert!(is_image(b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!is_image(b"RIFF\0\0\0\0WAVE"));
        assert!(!is_image(b"<svg></svg>"));
        assert!(!is_image(b""));
    }

    const W: &str = "_|WARNING:-DO-NOT-SHARE-THIS.--Sharing-this-will-allow-someone-to-log-in-as-you-and-to-steal-your-ROBUX-and-items.|_";

    #[test]
    fn finds_cookies_in_pasted_lists() {
        let (a, b) = (format!("{W}ABC123"), format!("{W}CAEaAh+/x="));
        let text = format!("user:pass:{a}
  {b}  
.ROBLOSECURITY={a};
\"{b}\", other
nothing here
{W}
{a} {b}");
        assert_eq!(find_cookies(&text), [a.clone(), b.clone()]);
        assert_eq!(find_cookies(&format!("{a}:user:pass")), std::slice::from_ref(&a));
        assert_eq!(find_cookies(&format!("{a}\u{201d}\u{200b}")), [a], "a smart quote or zero-width space ends it");
        assert!(find_cookies("no cookies").is_empty());
    }

    #[test]
    fn reads_roblox_account_manager_json() {
        let json = br#"[{"SecurityToken":"tok","Username":"u","Alias":"farm","Description":"note","Group":"Default"},{"SecurityToken":"","Alias":null}]"#;
        let list = ram_accounts(json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].0.as_deref(), list[0].1.alias.as_str(), list[0].1.notes.as_str()), (Some("tok"), "farm", "note"));
        assert!(list[1].0.is_none() && list[1].1.alias.is_empty());
        let bom = [b"\xEF\xBB\xBF".as_slice(), b"[]"].concat();
        assert!(ram_accounts(&bom).unwrap().is_empty());
        assert!(ram_accounts(b"{}").is_err());
    }

    #[test]
    fn shutdown_delays() {
        let now = 1_000_000_000_000;
        assert_eq!(shutdown_secs(None, Some(3600), now).unwrap(), 3600);
        // `in_secs` wins; a time is rounded up to the next second.
        assert_eq!(shutdown_secs(Some(now + 5_000_000), Some(60), now).unwrap(), 60);
        assert_eq!(shutdown_secs(Some(now + 90_001), None, now).unwrap(), 91);
        for bad in [(None, None), (None, Some(59)), (Some(now - 1000), None), (Some(now + 59_000), None), (None, Some(7 * 24 * 3600 + 1))] {
            assert!(shutdown_secs(bad.0, bad.1, now).is_err(), "{bad:?}");
        }
        assert_eq!(shutdown_secs(None, Some(7 * 24 * 3600), now).unwrap(), 7 * 24 * 3600);
    }

    #[test]
    fn the_suggested_panic_hotkey_parses() {
        assert!(crate::model::Settings::default().panic_hotkey.is_empty(), "off until the user picks one");
        let k = "Ctrl+Shift+F12";
        assert!(k.parse::<tauri_plugin_global_shortcut::Shortcut>().is_ok(), "{k}");
        assert!("Ctrl+Shift+".parse::<tauri_plugin_global_shortcut::Shortcut>().is_err());
    }

    #[test]
    fn game_info_keeps_the_asked_place() {
        let g = GameDetails {
            universe_id: 994732206,
            root_place_id: 2753915549,
            name: "Blox Fruits".into(),
            creator: "Gamer Robot Inc".into(),
            playing: 193096,
            visits: 65079604670,
            max_players: 12,
            private_servers: true,
            ..Default::default()
        };
        let info = game_info_of(7449423635, g, Some("https://tr.rbxcdn.com/i".into()));
        let want = GameInfo {
            place_id: 7449423635,
            universe_id: 994732206,
            root_place_id: 2753915549,
            name: "Blox Fruits".into(),
            creator: "Gamer Robot Inc".into(),
            playing: 193096,
            visits: 65079604670,
            max_players: 12,
            icon_url: Some("https://tr.rbxcdn.com/i".into()),
            private_servers: true,
        };
        assert_eq!(info, want);
        // What the cache stores reads back the same.
        assert_eq!(serde_json::from_str::<GameInfo>(&serde_json::to_string(&info).unwrap()).unwrap(), want);
    }

    #[test]
    fn cookie_input_forms() {
        for raw in ["abc123", " abc123 ", "\"abc123\"", ".ROBLOSECURITY=abc123;", "'.ROBLOSECURITY=abc123'"] {
            assert_eq!(normalize_cookie(raw).unwrap().expose(), "abc123", "{raw}");
        }
        assert!(normalize_cookie("").is_err());
        assert!(normalize_cookie("has space").is_err());
        assert!(normalize_cookie(".ROBLOSECURITY=").is_err());
    }
}
