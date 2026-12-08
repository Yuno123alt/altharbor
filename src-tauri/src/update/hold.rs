//! The update hold: nothing is saved or launched between the database snapshot and confirmed
//! health, so a rollback (which restores the snapshot) can't lose anything.
//!
//! - `Installing`: the old version, from "Install and restart" until it quits.
//! - `Probation`: the new version, from its start until the watchdog confirms health.
//!
//! While either is on, every command not on the read-only list is refused (default deny, in
//! `main_only`), and launches, batches and auto-rejoin check `refusal` where they check Roblox's
//! own installer.

use std::sync::atomic::{AtomicU8, Ordering};

static HOLD: AtomicU8 = AtomicU8::new(NONE);
const NONE: u8 = 0;
const INSTALLING: u8 = 1;
const PROBATION: u8 = 2;

/// Commands that only read and stay allowed during a hold, so the UI can still show itself.
/// Anything not listed (including any command added later) is refused.
pub const READ_ONLY: &[&str] = &[
    "vault_status",
    "app_activity",
    "splash_done",
    "accounts_list",
    "favourites_list",
    "instances_list",
    "afk_status",
    "keep_awake_status",
    "instances_metrics",
    "system_usage",
    "multi_instance_status",
    "bandwidth_status",
    "crashes_list",
    "diagnostics_text",
    "server_history",
    "discord_get",
    "bulk_current",
    "data_dir_info",
    "debug_tail",
    // The UI's own log lines go to the log file, not the database.
    "debug_log",
    "background_get",
    "shutdown_status",
    "groups_list",
    "resources_status",
    "signup_status",
    "bench_status",
    "settings_get",
    "network_status",
    "playtime_list",
    "self_update_status",
    "self_update_state",
    "update_ui_mounted",
];

/// Starts the old version's hold; false when a hold is already on.
pub fn begin_installing() -> bool {
    HOLD.compare_exchange(NONE, INSTALLING, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Ends the old version's hold when the install stopped before AltHarbor quit.
pub fn end_installing() {
    let _ = HOLD.compare_exchange(INSTALLING, NONE, Ordering::SeqCst, Ordering::SeqCst);
}

pub fn begin_probation() {
    HOLD.store(PROBATION, Ordering::SeqCst);
}

/// Only after the watchdog's authenticated confirmation (`probation`).
pub fn end_probation() {
    let _ = HOLD.compare_exchange(PROBATION, NONE, Ordering::SeqCst, Ordering::SeqCst);
}

#[cfg(test)]
pub fn in_probation() -> bool {
    HOLD.load(Ordering::SeqCst) == PROBATION
}

#[cfg(test)]
pub fn active() -> bool {
    HOLD.load(Ordering::SeqCst) != NONE
}

/// Why a change or launch is refused now; None when there is no hold.
pub fn refusal() -> Option<String> {
    match HOLD.load(Ordering::SeqCst) {
        INSTALLING => Some(tr!("AltHarbor is installing an update. Nothing can be changed or launched until it restarts.")),
        PROBATION => Some(tr!("AltHarbor is finishing an update. Changes and launches wait until it has started safely.")),
        _ => None,
    }
}

/// For the command gate: the refusal for `command`, or None when it may run.
pub fn refuses(command: &str) -> Option<String> {
    if READ_ONLY.contains(&command) {
        return None;
    }
    refusal()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The hold is process-wide: tests that change it run one at a time.
    pub static SERIAL: Mutex<()> = Mutex::new(());

    fn registered() -> Vec<String> {
        let main = include_str!("../main.rs");
        let list = &main[main.find("generate_handler![").unwrap()..];
        let list = &list[..list.find("])").unwrap()];
        list.split(',').filter_map(|s| s.trim().rsplit("::").next().map(str::to_owned)).filter(|s| !s.is_empty() && !s.contains('[')).collect()
    }

    #[test]
    fn hold_refuses_every_write_and_allows_only_reads() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let cmds = registered();
        assert!(cmds.len() > 100, "parsed the command list ({})", cmds.len());
        for r in READ_ONLY {
            assert!(cmds.iter().any(|c| c == r), "{r} is a registered command");
        }
        // Nothing that changes things is on the read-only list (the verb is the name's last word).
        for r in READ_ONLY {
            let verb = r.rsplit('_').next().unwrap();
            for w in ["set", "save", "remove", "add", "import", "launch", "update", "move", "delete", "close", "kill", "start", "commit", "unlock", "install", "apply", "reorder", "cookies"] {
                assert_ne!(verb, w, "{r} looks like a write");
            }
        }
        assert!(refuses("account_update").is_none(), "no hold, nothing refused");
        assert!(begin_installing());
        assert!(!begin_installing(), "only one hold");
        for c in &cmds {
            assert_eq!(refuses(c).is_some(), !READ_ONLY.contains(&c.as_str()), "{c}");
        }
        for c in ["launch", "bulk_launch", "account_update", "backup_import", "settings_set", "vault_unlock", "signup_commit", "roblox_install", "brand_new_command"] {
            assert!(refuses(c).is_some(), "{c} refused while installing");
        }
        end_installing();
        begin_probation();
        assert!(in_probation() && refuses("accounts_remove").is_some() && refuses("settings_get").is_none());
        end_installing();
        assert!(in_probation(), "ending an install hold doesn't end probation");
        end_probation();
        assert!(!active() && refusal().is_none());
    }

    /// The command gate in `main_only` asks this module before any command runs.
    #[test]
    fn every_command_passes_the_gate() {
        let main = include_str!("../main.rs");
        let gate = &main[main.find("fn main_only(").unwrap()..];
        let gate = &gate[..gate.find("
}").unwrap()];
        assert!(gate.contains("update::hold::refuses(invoke.message.command())"));
        assert!(main.contains(".invoke_handler(main_only(tauri::generate_handler!["));
    }

    /// Launches, batches, moves and auto-rejoins ask `admission` for the holds; none checks them by hand.
    #[test]
    fn every_launch_path_asks_admission_for_the_holds() {
        for (file, src, needle) in [
            ("commands.rs", crate::commands::SOURCE, "admission::holds("),
            ("commands.rs", crate::commands::SOURCE, "admission::precheck("),
            ("instances/rejoin.rs", include_str!("../instances/rejoin.rs"), "admission::holds("),
            ("launcher/bulk.rs", crate::launcher::bulk::SOURCE, "admission::holds("),
        ] {
            assert!(src.contains(needle), "{file} no longer calls {needle}");
        }
        for (file, src) in [
            ("commands.rs", crate::commands::SOURCE),
            ("instances/rejoin.rs", include_str!("../instances/rejoin.rs")),
            ("launcher/bulk.rs", crate::launcher::bulk::SOURCE),
        ] {
            assert!(!src.contains("if s.update.installing()") && !src.contains("hold::refusal()"), "{file} checks a hold by hand instead of through admission");
        }
    }

    /// A move closes its old client first, so admission is asked before `close_all`.
    #[test]
    fn a_move_asks_admission_before_it_closes_the_old_client() {
        let src = crate::commands::SOURCE;
        let body = &src[src.find("pub async fn instance_move(").unwrap()..];
        let before_close = &body[..body.find("close_all(").unwrap()];
        assert!(before_close.contains("admission::precheck("), "admission is not asked before the old client closes");
    }
}
