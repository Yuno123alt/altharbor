//! The optional account health scan: every few hours, re-check each account's sign-in and ban.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::App;

/// A scan is due once `hours` (0: never) have passed since the last one.
fn due(hours: u32, since_last: Duration) -> bool {
    hours > 0 && since_last >= Duration::from_secs(u64::from(hours) * 3600)
}

/// Checks every few minutes whether the setting says a scan is due. The first scan comes a full
/// interval after AltHarbor starts, never at launch.
pub fn spawn(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let s = handle.state::<App>();
            let hours = s.db.settings().map_or(0, |v| v.health_scan_hours);
            if hours == 0 {
                last = Instant::now();
                continue;
            }
            if !due(hours, last.elapsed()) || s.vault.is_locked() {
                continue;
            }
            last = Instant::now();
            log::info!("health scan: checking every account");
            if let Err(e) = crate::commands::validate_accounts(&handle, &s, None).await {
                log::warn!("health scan failed: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_is_due_only_after_the_chosen_hours() {
        let h = |n: u64| Duration::from_secs(n * 3600);
        assert!(!due(0, h(1000)), "0 hours: never");
        assert!(!due(6, h(5) + Duration::from_secs(3599)));
        assert!(due(6, h(6)));
        assert!(due(24, h(48)));
    }
}
