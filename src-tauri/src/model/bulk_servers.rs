//! Bulk launches and the server browser.

use super::*;

// ---------- M5: bulk launch ----------

/// How a bulk launch places its accounts: all in one server, or each in a different one
/// (public-game targets only; targets that already name one server ignore it).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SameServer {
    /// Each account is matched by Roblox on its own.
    #[default]
    Off,
    /// Choose one server with room for everyone from the server list, then send each account
    /// to it (`RequestGameJob`).
    PickFirst,
    /// Launch the first account normally, read its server from its client log (presence as a
    /// fallback), send the rest there.
    FollowFirst,
    /// Each account to a private server it owns of the game; one without goes `RandomPublic`.
    OwnPrivate,
    /// Each account to a different public server with room, picked at random from the list.
    RandomPublic,
    /// Each account to a different public server with room, the closest first (`BestLatency`).
    Closest,
    /// Each account to a different public server with room, the most players first.
    MostFull,
    /// Each account to a different public server with room, the fewest players first.
    MostEmpty,
}

impl SameServer {
    /// Each account in a different server.
    pub fn spreads(self) -> bool {
        matches!(self, Self::OwnPrivate | Self::RandomPublic | Self::Closest | Self::MostFull | Self::MostEmpty)
    }
}

#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BulkRequest {
    /// Launch order.
    pub account_ids: Vec<i64>,
    pub target: LaunchTarget,
    /// Wait between launches; clamped to 2 000..=60 000, ±1 s jitter is added.
    pub delay_ms: u32,
    pub same_server: SameServer,
    /// Marked as used once the first client starts.
    pub favourite_id: Option<i64>,
    /// FPS cap for each of these launches, instead of each account's and the default; None:
    /// those.
    #[serde(default)]
    pub fps_cap: Option<u32>,
}

/// One account's progress. After `Starting` it mirrors its client (`Instance`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum BulkStage {
    Queued,
    /// Resolving the target / getting the ticket.
    Ticket,
    /// The client was started; its log isn't bound yet.
    Starting,
    Joining,
    InGame,
    /// Disconnected, and its account allows that (`allow_disconnect`).
    Done,
    Failed { message: String },
    Cancelled,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BulkItem {
    pub account_id: i64,
    /// The Roblox user the account was when the batch started (account ids are reused).
    pub user_id: i64,
    pub stage: BulkStage,
    /// The tracked client, once started.
    pub instance_id: Option<String>,
}

/// The whole batch; `bulk://progress` carries it on every change.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BulkProgress {
    pub batch_id: String,
    pub target: LaunchTarget,
    pub same_server: SameServer,
    pub delay_ms: u32,
    /// The server everyone is sent to, once known.
    pub job_id: Option<String>,
    pub items: Vec<BulkItem>,
    /// Why the batch stopped early ("Cancelled", a challenge, a wrong account); None while it
    /// runs and after a normal finish.
    pub stopped: Option<String>,
    /// No more launches or stage changes will come.
    pub done: bool,
    /// Something the user should know (no server had room, the first account's server
    /// couldn't be read, ...).
    pub note: Option<String>,
}

// ---------- M5/M6: servers ----------

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ServerOrder {
    OccupancyDesc,
    OccupancyAsc,
    /// Needs a cookie.
    Recommended,
    /// Needs a cookie.
    BestLatency,
}

/// One public server. Roblox may leave anything but id / maxPlayers / playing out.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameServer {
    /// The job id (a GUID).
    pub id: String,
    pub playing: i32,
    pub max_players: i32,
    pub fps: Option<f64>,
    pub ping: Option<i64>,
    pub friend_count: Option<i32>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ServerPage {
    pub servers: Vec<GameServer>,
    /// Opaque; None on the last page.
    pub next_cursor: Option<String>,
}

// ---------- M6: server browser ----------

/// What the Servers view shows about a game.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameInfo {
    /// The place that was asked about (may differ from the root place).
    pub place_id: i64,
    pub universe_id: i64,
    pub root_place_id: i64,
    pub name: String,
    pub creator: String,
    pub playing: i64,
    pub visits: i64,
    pub max_players: i32,
    /// 150×150 icon on *.rbxcdn.com, when Roblox has one.
    pub icon_url: Option<String>,
    /// The game sells private servers.
    pub private_servers: bool,
}

/// One private server of a place, as one account sees it.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrivateServer {
    pub vip_server_id: i64,
    pub name: String,
    pub owner_id: Option<i64>,
    pub owner_name: Option<String>,
    pub playing: i32,
    pub max_players: i32,
    /// The running server's job id, when it runs.
    pub job_id: Option<String>,
    /// Only when this account can join it (launch with `LaunchTarget::PrivateAccess`).
    pub access_code: Option<String>,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrivateServerPage {
    pub servers: Vec<PrivateServer>,
    /// Opaque; None on the last page.
    pub next_cursor: Option<String>,
    /// Roblox says this account may not join servers of this game (`gameJoinRestricted`).
    pub join_restricted: bool,
}

/// A private server as its owner manages it (`GET /v1/vip-servers/{id}`), without its join
/// secrets. Missing fields read as off / empty.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrivateServerSettings {
    pub vip_server_id: i64,
    pub name: String,
    /// The server is on (anyone allowed can join).
    pub active: bool,
    pub friends_allowed: bool,
    pub allowed_users: Vec<AllowedUser>,
    /// Auto-renew is on: Robux are spent each month.
    pub renews: bool,
    pub expired: bool,
    /// When the paid time ends (ISO 8601), when Roblox says.
    pub expires: Option<String>,
    /// Robux a month, when Roblox says.
    pub price: Option<i64>,
}

/// A player the owner let into a private server.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AllowedUser {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
}

/// What `private_server_update` changes; unset (and empty) parts are not sent.
#[derive(Deserialize, TS, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrivateServerPatch {
    /// Trimmed; an empty name is refused.
    #[ts(optional)]
    pub name: Option<String>,
    #[ts(optional)]
    pub active: Option<bool>,
    /// `Some(true)` makes a new invite link; the old one stops working.
    #[ts(optional)]
    pub new_join_code: Option<bool>,
    #[ts(optional)]
    pub friends_allowed: Option<bool>,
    /// User ids.
    #[ts(optional)]
    pub users_to_add: Option<Vec<i64>>,
    /// User ids.
    #[ts(optional)]
    pub users_to_remove: Option<Vec<i64>>,
}

/// Buying a private server (spends Robux). Roblox refuses, charging nothing, when
/// `expected_price` isn't the real price.
#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PrivateServerBuy {
    /// The paying account.
    pub account_id: i64,
    pub universe_id: i64,
    /// Trimmed; an empty name is refused.
    pub name: String,
    pub expected_price: i64,
    /// A UUID made once per buy dialog, so a repeated click can't buy twice.
    pub idempotency_key: String,
}
