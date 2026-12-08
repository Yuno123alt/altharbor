//! The Roblox client, app updates, news and data folders.

use super::*;

// ---------- M7 ----------

/// The Roblox client AltHarbor would start.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RobloxClient {
    /// None when Roblox isn't installed.
    pub path: Option<String>,
    /// A bootstrapper (e.g. Bloxstrap) handles launches; it keeps Roblox up to date itself, so
    /// AltHarbor never updates or installs over it.
    pub bootstrapper: bool,
    /// The installed version: the `Versions\version-…` folder the client is in. None when not
    /// installed, for a bootstrapper, or a client outside such a folder.
    pub version: Option<String>,
    /// Roblox's live version (`clientVersionUpload`), once checked (at start, every 30 min).
    pub latest: Option<String>,
    /// Both versions are known and differ (`launcher::update::outdated`).
    pub outdated: bool,
}

/// AltHarbor's own version and a newer published release, once found (`self_update`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AppUpdate {
    pub current: String,
    /// The newer version (`x.y.z`); None when up to date or not checked yet.
    pub available: Option<String>,
}

/// Where a News item comes from (`news`). Roblox client updates are the UI's own, from `roblox_client`.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NewsSource {
    Roalt,
    Devforum,
    Newsroom,
}

/// One item of Home's News tab.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewsItem {
    /// The same on every fetch: what "read" is kept by.
    pub id: String,
    pub source: NewsSource,
    pub title: String,
    /// Plain text; a AltHarbor release's notes as Markdown.
    pub summary: String,
    /// Rebuilt from ids and slugs on the source's own host, never taken as given.
    pub url: String,
    /// RFC 3339, or `YYYY-MM` where the source names only the month (the newsroom).
    pub published: String,
    /// A AltHarbor release's version (`x.y.z`).
    pub version: Option<String>,
}

/// Newest first; a source that couldn't be read is left out and named in `failed`.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct News {
    pub items: Vec<NewsItem>,
    pub failed: Vec<NewsSource>,
}

/// Where `roblox_install` is (`roblox://install`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "stage", rename_all = "camelCase")]
#[ts(export)]
pub enum InstallProgress {
    Downloading { percent: u8 },
    /// Checking the installer's Authenticode signature.
    Verifying,
    /// Roblox's installer runs.
    Installing,
    Done,
    Error { message: String },
}

/// Where AltHarbor keeps its data.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DataDir {
    pub path: String,
    /// `%LOCALAPPDATA%\AltHarbor` (not moved).
    pub default: bool,
    /// Set for test runs (`ROALT_DATA_DIR`): moving is not offered.
    pub overridden: bool,
}

/// Why a client ended badly (`crashes_list`).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CrashKind {
    /// Ended without AltHarbor closing it and without a disconnect in its log.
    Crash,
    /// Roblox disconnected it (kick, shutdown, connection lost).
    Disconnect,
    /// Its window stopped responding.
    Hang,
    /// AltHarbor restarted it: its memory stayed over `Settings.mem_restart_mb`.
    Mem,
}

impl CrashKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crash => "crash",
            Self::Disconnect => "disconnect",
            Self::Hang => "hang",
            Self::Mem => "mem",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "disconnect" => Self::Disconnect,
            "hang" => Self::Hang,
            "mem" => Self::Mem,
            "crash" => Self::Crash,
            other => {
                log::debug!("unrecognised crash kind {other:?}");
                Self::Crash
            }
        }
    }
}
