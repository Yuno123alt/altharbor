//! Choosing the server each account joins.

use super::*;

/// One page of the place's servers (Recommended, full ones left out; the fullest first if
/// Roblox refuses Recommended for this account) and `choose_server`.
pub(super) async fn pick_server(
    api: &crate::roblox_api::Client,
    account_id: i64,
    cookie: &Secret,
    place_id: i64,
    n: usize,
) -> Result<Option<String>> {
    Ok(choose_server(&server_page(api, account_id, cookie, place_id, ServerOrder::Recommended).await?, n))
}

/// The emptiest public server with room for one more that isn't `current`: where a moved client
/// hops to (`commands::instance_move`). Order-free, so a page in any order gives the same pick.
pub fn smallest_other(servers: &[GameServer], current: &str) -> Option<String> {
    servers
        .iter()
        .filter(|s| is_uuid(&s.id) && !s.id.eq_ignore_ascii_case(current) && s.playing >= 0 && s.playing < s.max_players)
        .min_by_key(|s| s.playing)
        .map(|s| s.id.clone())
}

/// One page of the place's servers in `order`, full ones left out; the fullest first if Roblox
/// refuses `order` for this account.
pub(crate) async fn server_page(
    api: &crate::roblox_api::Client,
    account_id: i64,
    cookie: &Secret,
    place_id: i64,
    order: ServerOrder,
) -> Result<Vec<GameServer>> {
    let list = |order| api.servers_public(account_id, Some(cookie), place_id, order, true, 100, None);
    let page = match list(order).await {
        Err(AppError::Invalid(_)) => list(ServerOrder::OccupancyDesc).await?,
        r => r?,
    };
    Ok(page.servers)
}

/// Where a spreading batch sends its accounts: the game, and the public servers not handed out yet.
pub(super) struct Spread {
    pub(super) place_id: i64,
    pub(super) public: VecDeque<String>,
}

/// The public servers a spreading batch in `mode` hands out (pure): by player count for Most
/// full and Most empty (also when Roblox refused that order and sent the fullest first), shuffled
/// for Random and Own private, as listed for Closest.
pub fn spread_list(mut servers: Vec<GameServer>, mode: SameServer) -> VecDeque<String> {
    match mode {
        SameServer::MostFull => servers.sort_by_key(|s| std::cmp::Reverse(s.playing)),
        SameServer::MostEmpty => servers.sort_by_key(|s| s.playing),
        _ => {}
    }
    spread_servers(&servers, matches!(mode, SameServer::RandomPublic | SameServer::OwnPrivate))
}

/// Public servers for a spreading batch, one per account: GUID ids with room for one more and a
/// spare seat, each once, in list order or shuffled.
pub fn spread_servers(servers: &[GameServer], shuffle: bool) -> VecDeque<String> {
    let mut seen = HashSet::new();
    let mut ids: Vec<String> = servers
        .iter()
        .filter(|s| is_uuid(&s.id) && s.playing >= 0 && i64::from(s.playing) + 2 <= i64::from(s.max_players))
        .filter(|s| seen.insert(s.id.as_str()))
        .map(|s| s.id.clone())
        .collect();
    if shuffle {
        ids.sort_by_cached_key(|_| Uuid::new_v4().as_u128());
    }
    ids.into()
}

/// The access code of a private server `user_id` owns and may join.
pub(super) fn own_server(servers: &[PrivateServer], user_id: i64) -> Option<String> {
    servers.iter().filter(|p| p.owner_id == Some(user_id)).find_map(|p| p.access_code.clone())
}
