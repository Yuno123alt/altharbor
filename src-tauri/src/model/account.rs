//! Vaults, accounts and groups.

use super::*;

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum VaultMode {
    /// Data key wrapped with Windows DPAPI for the current user; opens without a prompt.
    Dpapi,
    /// Data key wrapped with a key derived from a master password (and DPAPI on top).
    Master,
}

#[derive(Serialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VaultStatus {
    pub mode: VaultMode,
    pub locked: bool,
    pub accounts: u32,
    pub auto_lock_minutes: u32,
    /// A recovery code exists for the master password.
    pub has_recovery: bool,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum AccountStatus {
    Unknown,
    Valid,
    Invalid,
    /// Roblox asked for a human check (captcha / 2SV) on the last validation.
    Challenged,
}

impl AccountStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::Challenged => "challenged",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "valid" => Self::Valid,
            "invalid" => Self::Invalid,
            "challenged" => Self::Challenged,
            "unknown" => Self::Unknown,
            other => {
                log::debug!("unrecognised account status {other:?}");
                Self::Unknown
            }
        }
    }
}

/// What Roblox's status page says right now (`roblox_status`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RobloxStatus {
    /// Everything is operational.
    pub operational: bool,
    /// The page's overall status, such as "Operational" or "Partial Service Disruption".
    pub overall: String,
    /// When the page last changed (ISO 8601, as the page gives it).
    pub updated: String,
    /// Each part that isn't operational: "Player > Avatar: Partial Service Disruption".
    pub problems: Vec<String>,
    pub incidents: Vec<String>,
    /// Active and upcoming maintenance.
    pub maintenance: Vec<String>,
}

/// A punishment Roblox reported for an account.
#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountBan {
    /// What Roblox told the user.
    pub reason: String,
    /// Unix ms the ban ends; None: permanent.
    pub ends_at: Option<i64>,
}

/// One stored account as the UI sees it. Never carries the cookie.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountSummary {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub alias: String,
    pub notes: String,
    pub color: Option<String>,
    pub favourite: bool,
    pub sort_order: i64,
    pub group_ids: Vec<i64>,
    pub status: AccountStatus,
    /// Unix ms.
    pub status_checked_at: Option<i64>,
    /// Unix ms.
    pub created_at: i64,
    /// Its clients may stay disconnected: never rejoined or restarted, and a batch counts a
    /// disconnect as done.
    pub allow_disconnect: bool,
    /// Extra client arguments, used instead of `Settings.launch_args`; None: the default.
    pub launch_args: Option<String>,
    /// No Discord alerts about this account's clients (batch summaries and status still go).
    pub discord_muted: bool,
    /// Target FPS for its launches, used instead of `Settings.fps_cap`; None: the default.
    pub fps_cap: Option<u32>,
    /// Its clients keep the user's own graphics: no lowest graphics or lighter rendering.
    pub full_quality: bool,
    /// The user's own account (at most one): listed first, left out of select-all while
    /// `Settings.protect_main`, and confirmed before removal or showing its cookie.
    pub main: bool,
    /// Listed after MAIN and before the rest of its group.
    pub pinned: bool,
    /// The ban found by the last health scan; None: none known.
    pub ban: Option<AccountBan>,
    /// Unix ms its cookie was added or last replaced (Roblox rotates it on use).
    pub cookie_at: i64,
    /// Its own FFlags (`launcher::flags`), used while `Settings.custom_flags_scope` is Account.
    pub custom_flags: BTreeMap<String, String>,
}

/// Partial update from the UI; `None` leaves a field as it is.
/// `color: Some("")` clears the colour.
#[derive(Deserialize, TS, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountPatch {
    #[ts(optional)]
    pub alias: Option<String>,
    #[ts(optional)]
    pub notes: Option<String>,
    #[ts(optional)]
    pub color: Option<String>,
    #[ts(optional)]
    pub favourite: Option<bool>,
    #[ts(optional)]
    pub group_ids: Option<Vec<i64>>,
    #[ts(optional)]
    pub allow_disconnect: Option<bool>,
    /// `Some("")` goes back to the default from Settings.
    #[ts(optional)]
    pub launch_args: Option<String>,
    #[ts(optional)]
    pub discord_muted: Option<bool>,
    /// `Some(0)` goes back to the default from Settings; else 5..=360.
    #[ts(optional)]
    pub fps_cap: Option<u32>,
    #[ts(optional)]
    pub full_quality: Option<bool>,
    /// `Some(true)` also unmarks the previous MAIN.
    #[ts(optional)]
    pub main: Option<bool>,
    #[ts(optional)]
    pub pinned: Option<bool>,
    /// Replaces the account's own FFlags (`launcher::flags::check` rules); empty: none.
    #[ts(optional)]
    pub custom_flags: Option<BTreeMap<String, String>>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub sort_order: i64,
}

/// Create (`id: None`) or rename / recolour a group.
#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupInput {
    #[ts(optional)]
    pub id: Option<i64>,
    pub name: String,
    #[ts(optional)]
    pub color: Option<String>,
}
