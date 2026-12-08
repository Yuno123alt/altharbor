//! Playtime, server visits, crashes and notices.

use super::*;

/// One account's time in one place (`Db::playtime`), from the clients AltHarbor followed.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaytimeRow {
    pub account_id: i64,
    pub place_id: i64,
    /// In a game, not teleporting.
    pub ms: i64,
    /// Unix ms.
    pub last_played: i64,
}

/// A server an account's client reached (the newest 50 per account are kept).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ServerVisit {
    pub place_id: i64,
    pub job_id: String,
    /// Can't be joined by its id alone (a private server, whose code isn't kept, or wherever a
    /// teleport led): listed only.
    pub private: bool,
    /// Unix ms.
    #[ts(type = "number")]
    pub joined_at: i64,
}

/// One client that crashed, was disconnected or hung (the newest 200 are kept).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Crash {
    pub id: i64,
    /// The `Instance` it was.
    pub instance_id: String,
    pub account_id: i64,
    pub kind: CrashKind,
    /// Unix ms it ended.
    pub at: i64,
    /// From launch to end.
    pub uptime_ms: i64,
    /// What its log said (disconnect reason, redacted to plain text), if anything.
    pub reason: Option<String>,
    pub place_id: Option<i64>,
    /// Its client log was found ("Open log"); the path itself stays in the backend.
    pub has_log: bool,
}

/// A message for the user from the backend (`app://notice`), shown as a toast.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Notice {
    pub error: bool,
    pub message: String,
}
