//! Launch targets, instances and their metrics.

use super::*;

/// Where to launch. Ids are numbers; codes stay strings (link codes can be 25-32 digits).
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum LaunchTarget {
    /// A game (its start place); `launch_data` ≤ 200 bytes goes to the game.
    Place { place_id: i64, launch_data: Option<String> },
    /// One server (job) of a place.
    Server { place_id: i64, job_id: String },
    /// Private server via its link code (classic `?privateServerLinkCode=` links).
    PrivateLink { place_id: i64, link_code: String },
    /// Private server via its access code (a GUID).
    PrivateAccess { place_id: i64, access_code: String },
    /// `roblox.com/share?code=..&type=..`: resolved with the launching account's cookie.
    ShareLink { code: String, link_type: String },
    /// `roblox.com/share?code=..&v=v2`.
    ShareLinkV2 { code: String },
    /// A game named by universe; launched at its root place.
    Universe { universe_id: i64 },
    /// Join whatever server this user is in.
    FollowUser { user_id: i64 },
}

/// What `target_parse` made of pasted text.
#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum ParsedInput {
    Target { target: LaunchTarget },
    /// A bare job id: the UI must ask for the place.
    JobIdOnly { job_id: String },
    /// `@name` or a bare username: look it up, then follow.
    Username { name: String },
    Invalid { reason: String },
    Unsupported { reason: String },
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Favourite {
    pub id: i64,
    pub name: String,
    pub target: LaunchTarget,
    /// Accounts a one-click (or tray) launch uses.
    pub account_ids: Vec<i64>,
    pub in_tray: bool,
    pub sort_order: i64,
    /// Unix ms.
    pub last_used_at: Option<i64>,
}

#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FavouriteInput {
    #[ts(optional)]
    pub id: Option<i64>,
    pub name: String,
    pub target: LaunchTarget,
    pub account_ids: Vec<i64>,
    pub in_tray: bool,
}

/// Someone an account can join: a friend online on Roblox, or another stored account.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JoinCandidate {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    /// Set when this is one of the stored accounts.
    pub account_id: Option<i64>,
    pub presence: Presence,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UserRef {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
}

/// A client AltHarbor started.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LaunchInfo {
    pub account_id: i64,
    /// Process id of what was started (the Roblox client, or a bootstrapper such as Bloxstrap).
    pub pid: u32,
    /// The `browsertrackerid` this launch used; the client's log names it.
    pub browser_tracker_id: i64,
    /// The place it was sent to, when known before the client starts.
    pub place_id: Option<i64>,
    /// Unix ms.
    pub started_at: i64,
    /// True when a bootstrapper (not RobloxPlayerBeta.exe) handled the launch.
    pub via_bootstrapper: bool,
    /// Something the user should know (expired share link, launch data left out).
    pub warning: Option<String>,
    /// This launch's own FPS cap, used instead of the account's and the default; None: those.
    pub fps_cap: Option<u32>,
    /// Start time of `pid` (Unix s, 0: already gone), so a reused PID is never taken for it.
    #[serde(skip)]
    #[ts(skip)]
    pub pid_start: Option<u64>,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum InstanceState {
    /// Process started, its log not found yet.
    Starting,
    /// Log found; joining a server.
    Joining,
    InGame,
    /// Lost the server (kick, shutdown, network); the client may still be open.
    Disconnected,
    Exited,
}

/// A Roblox client AltHarbor started and is following.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Instance {
    pub id: String,
    pub account_id: i64,
    pub pid: u32,
    pub state: InstanceState,
    pub target: LaunchTarget,
    pub place_id: Option<i64>,
    pub job_id: Option<String>,
    /// Unix ms.
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub via_bootstrapper: bool,
    /// Why it ended or what went wrong: "Closed", "Replaced by another Roblox client",
    /// "Signed in as another account", "Roblox wants a human check", ...
    pub note: Option<String>,
    /// How many auto-rejoins led to this client (0: launched by the user).
    pub rejoins: u32,
    pub limits: Limits,
    /// Anti-AFK presses keys in it (when on in Settings); false: opted out.
    pub anti_afk: bool,
    /// Unix ms of its last anti-AFK key press.
    pub afk_at: Option<i64>,
    /// Held to `Settings.mem_throttle`'s CPU cap: its memory is over that limit.
    pub throttled: bool,
    /// Its window was made small by AltHarbor (`instance_micro`, `instances_tile`); "Normal size"
    /// puts it back.
    pub micro: bool,
    /// The client size it was made small at, when not the Settings tiny size (a window-layout cell):
    /// the tiny sweep keeps it at that, also after AltHarbor restarts.
    #[serde(default)]
    #[ts(skip)]
    pub micro_size: Option<(u32, u32)>,
    /// The FPS cap its launch asked for (`LaunchInfo::fps_cap`); a rejoin uses it again.
    pub fps_cap: Option<u32>,
    /// AltHarbor is working on relaunching it (`instances::rejoin`). Not kept over a restart of AltHarbor.
    #[serde(default, skip_deserializing)]
    pub relaunching: bool,
    /// Why that relaunch has to wait, while it does.
    #[serde(default, skip_deserializing)]
    pub relaunch_problem: Option<String>,
    /// `relaunch_problem` is only a wait for another launch to finish: nothing is wrong with this client.
    pub relaunch_waiting: bool,
    /// Its note is "Signed in as another account", "Roblox wants a human check" or "Roblox refused
    /// the sign-in (error 403)" (the note itself is translated, so the UI can't match its text).
    #[serde(default)]
    pub sign_in_problem: bool,
    /// What it really has now, settings' limits included (`limits` is only what was set on it).
    #[serde(default, skip_deserializing)]
    pub applied_limits: Limits,
}

/// What Windows holds one client to (instances::limits). Lasts as long as the client.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Limits {
    /// Hard cap on its CPU time, in percent of the whole machine (1-100); None: no cap.
    pub cpu_cap: Option<u8>,
    /// Efficiency mode: EcoQoS and below-normal priority, as Task Manager's.
    pub eco: bool,
    /// Trim its working set every this many minutes (0: never); None: `Settings.trim_every_min`.
    pub trim_every_min: Option<u32>,
    /// The CPU cores it may run on, one bit each (the first 53 cores: a JS number); None: all
    /// (or its share with `Settings.auto_spread`).
    #[ts(type = "number | null")]
    pub affinity: Option<u64>,
}

/// How busy the whole PC is (`system_usage`), sampled at most every 2 s.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SystemUsage {
    /// Of all cores; None on the first sample, which has nothing to compare with.
    pub cpu_pct: Option<f64>,
    pub mem_used_mb: f64,
    pub mem_total_mb: f64,
}

/// What one running client uses (`instances_metrics`), sampled at most every 2 s.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ClientMetrics {
    pub instance_id: String,
    pub pid: u32,
    /// Percent of the whole machine since the previous sample (None on the first one).
    pub cpu_pct: Option<f64>,
    /// Private working set (Task Manager's Memory column, what a trim lowers), MB.
    pub memory_mb: f64,
    /// The whole working set, shared pages too, MB.
    pub working_set_mb: f64,
    /// Private bytes (Task Manager's Commit size, what a leak grows and the memory limits watch), MB.
    pub private_mb: f64,
    /// Disk and network reads and writes, bytes per second since the previous sample.
    pub read_bps: Option<f64>,
    pub write_bps: Option<f64>,
    /// Use of its busiest GPU engine (Task Manager's GPU column), percent (None when Windows can't say).
    pub gpu_pct: Option<f64>,
    /// Dedicated GPU memory, MB (None when Windows can't say).
    pub gpu_mem_mb: Option<f64>,
}

/// The Roblox bandwidth limit (`bandwidth_status`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BandwidthStatus {
    /// The setting: what was last applied (0: none).
    pub kbps: u32,
    /// The policy AltHarbor set is in force: applied since Windows last started.
    pub active: bool,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MultiInstanceStatus {
    /// The setting.
    pub enabled: bool,
    /// The lock is actually held.
    pub active: bool,
    pub protect_shared_login: bool,
    /// PIDs of Roblox processes that stop the lock from being taken.
    pub blocked_by: Vec<u32>,
    pub message: Option<String>,
}
