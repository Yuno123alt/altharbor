//! Games and player statistics.

use super::*;

/// One of Roblox's Charts lists (Top Trending, Up-and-Coming, ...), for Browse's Popular.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameSort {
    pub id: String,
    /// As Roblox names it (in English).
    pub name: String,
    pub games: Vec<PopularGame>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PopularGame {
    pub universe_id: i64,
    pub root_place_id: i64,
    pub name: String,
    pub playing: i64,
    pub up_votes: i64,
    pub down_votes: i64,
    /// On Roblox's CDN; None when it has none yet.
    pub icon_url: Option<String>,
}

/// A game's numbers for its details panel (`game_stats`). A part that is None didn't answer.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameStats {
    pub universe_id: i64,
    pub playing: i64,
    pub visits: i64,
    pub favourites: i64,
    pub max_players: i32,
    /// ISO 8601, as Roblox sends them.
    pub created: Option<String>,
    pub updated: Option<String>,
    pub genre: Option<String>,
    pub subgenre: Option<String>,
    pub up_votes: Option<i64>,
    pub down_votes: Option<i64>,
    pub passes: Option<Vec<GamePass>>,
    pub badges: Option<Vec<GameBadge>>,
    /// The list goes on past what was read (more than 500, or Roblox stopped answering).
    pub more_passes: bool,
    pub more_badges: bool,
    pub age_rating: Option<AgeRating>,
    /// "MorphToR6", "MorphToR15" or "PlayerChoice", as Roblox says it.
    pub avatar_type: Option<String>,
    /// Anyone may copy it in Studio.
    pub copying: Option<bool>,
    /// Places in the game (its start place and sub-places).
    pub places: Option<i64>,
    /// About how many servers run now: players over server size, rounded up.
    pub servers: Option<i64>,
    /// Members of the group that made it.
    pub group_members: Option<i64>,
    pub archived: Option<bool>,
}

/// A game's age rating ("Mild", from 9 up) and why.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgeRating {
    /// Roblox's own words, in English.
    pub label: String,
    pub minimum_age: Option<i64>,
    /// "Violence (Repeated/Mild)", …
    pub descriptors: Vec<String>,
}

/// A Roblox player's profile numbers for Browse's player details (`player_stats`). A part that
/// is None didn't answer.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerStats {
    pub user_id: i64,
    pub name: String,
    pub display_name: String,
    pub verified: bool,
    pub banned: bool,
    /// ISO 8601.
    pub created: Option<String>,
    pub headshot_url: Option<String>,
    pub friends: Option<i64>,
    pub followers: Option<i64>,
    pub following: Option<i64>,
    /// As the Browse account sees it: where they play only when Roblox tells that account.
    pub presence: Option<PlayerPresence>,
    pub groups: Option<Vec<PlayerGroup>>,
    pub badges: Option<Vec<RobloxBadge>>,
    pub games: Option<Vec<PlayerGame>>,
    /// They made more games than were read.
    pub more_games: bool,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerPresence {
    /// 0 offline, 1 website, 2 in a game, 3 in Studio.
    pub kind: i64,
    /// The game's name, when Roblox tells.
    pub place: Option<String>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerGroup {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub members: i64,
}

/// A Roblox badge (Veteran, Friendship, …) a player holds.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RobloxBadge {
    pub id: i64,
    pub name: String,
    pub image_url: Option<String>,
}

/// A public game a player made.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerGame {
    pub universe_id: i64,
    pub place_id: i64,
    pub name: String,
    pub visits: i64,
}

/// A player's limiteds (`player_value`): `private` when their inventory is hidden.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerValue {
    pub private: bool,
    /// Another count was running and none was kept: nothing to show yet.
    pub busy: bool,
    pub value: Option<AccountValue>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GamePass {
    pub id: i64,
    pub name: String,
    /// Robux; None: off sale.
    pub price: Option<i64>,
    pub icon_url: Option<String>,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameBadge {
    pub id: i64,
    pub name: String,
    pub awarded: i64,
    pub awarded_yesterday: i64,
    /// The share of players who won it, 0..1 (Roblox's "win rate"; 0 when it has none).
    pub win_rate: f64,
    pub icon_url: Option<String>,
}

/// An account's limiteds, as last counted (`account_value`).
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountValue {
    /// Copies held.
    pub count: u32,
    /// Robux: RAP of every copy.
    pub rap: i64,
    /// Robux: each copy at its Rolimons value, else its RAP. None without Rolimons values.
    pub value: Option<i64>,
    /// The most valuable, highest first (at most 10).
    pub top: Vec<LimitedItem>,
    /// Not every copy was counted (the inventory is bigger than AltHarbor reads, or Roblox stopped answering).
    pub partial: bool,
    /// Unix ms.
    pub fetched_at: i64,
}

#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LimitedItem {
    pub asset_id: i64,
    pub name: String,
    pub copies: u32,
    /// Each.
    pub rap: i64,
    pub rolimons: Option<RolimonsItem>,
}

/// What Rolimons says about a limited (`rolimons::parse`).
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RolimonsItem {
    /// Robux; None: not valued.
    pub value: Option<i64>,
    /// 0 Terrible .. 4 Amazing.
    pub demand: Option<u8>,
    /// 0 Lowering, 1 Unstable, 2 Stable, 3 Raising, 4 Fluctuating.
    pub trend: Option<u8>,
    /// Its RAP is pushed above what it's worth.
    pub projected: bool,
    pub hyped: bool,
    pub rare: bool,
    pub acronym: Option<String>,
}
