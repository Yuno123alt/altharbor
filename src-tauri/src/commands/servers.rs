//! The server browser.

use super::*;

// ---------- servers ----------

/// The game behind a place: name, creator, players, icon, whether it sells private servers.
/// The game's name from what the app cached (`game_info`), however old; never asks Roblox.
pub(crate) fn cached_game_name(s: &App, place_id: i64) -> Option<String> {
    s.db.cache_get(&format!("game:{place_id}"), i64::MAX / 2, now_ms())
        .ok()
        .flatten()
        .and_then(|(json, _)| {
            serde_json::from_str::<GameInfo>(&json).inspect_err(|e| log::debug!("cached game {place_id} unreadable: {e}")).ok()
        })
        .map(|g| g.name)
}

/// Cached for `settings.cache_minutes` (key `game:<place_id>`, JSON of `GameInfo`). No cookie.
/// `NotFound` when Roblox knows no such place (no universe) or no such game.
#[tauri::command]
pub async fn game_info(s: State<'_, App>, place_id: i64) -> Result<GameInfo> {
    let key = format!("game:{place_id}");
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    if let Some((json, _)) = s.db.cache_get(&key, ttl, now_ms())?
        && let Ok(info) = serde_json::from_str::<GameInfo>(&json).inspect_err(|e| log::debug!("cached game {place_id} unreadable: {e}"))
    {
        return Ok(info);
    }
    // The place icon needs no universe, so it is asked alongside; it is optional.
    let (universe, icons) = tokio::join!(s.api.place_universe(place_id), s.api.place_icons(std::slice::from_ref(&place_id)));
    let universe = universe?.ok_or(AppError::NotFound)?;
    let game = s.api.games(&[universe]).await?.into_iter().find(|g| g.universe_id == universe).ok_or(AppError::NotFound)?;
    let info = game_info_of(place_id, game, icons.ok().and_then(|mut i| i.remove(&place_id)));
    // Without its icon (failed or still being made) it is asked for again next time.
    if info.icon_url.is_some() {
        let json = serde_json::to_string(&info).map_err(|e| AppError::Internal(e.to_string()))?;
        s.db.cache_put(&key, &json, now_ms())?;
    }
    Ok(info)
}

/// Roblox's Charts lists with their games' icons, for Browse's Popular. Cached for
/// `settings.cache_minutes` (key `popular`). No cookie.
#[tauri::command]
pub async fn games_popular(s: State<'_, App>) -> Result<Vec<GameSort>> {
    const KEY: &str = "popular";
    // One per run, as the website keeps one per visit.
    static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    if let Some((json, _)) = s.db.cache_get(KEY, ttl, now_ms())?
        && let Ok(sorts) = serde_json::from_str::<Vec<GameSort>>(&json).inspect_err(|e| log::debug!("cached popular games unreadable: {e}"))
    {
        return Ok(sorts);
    }
    let mut sorts = s.api.popular_games(SESSION.get_or_init(|| uuid::Uuid::new_v4().to_string())).await?;
    let mut ids: Vec<i64> = sorts.iter().flat_map(|s| s.games.iter().map(|g| g.universe_id)).collect();
    ids.sort_unstable();
    ids.dedup();
    // Icons are a nicety: the lists show without them.
    let (icons, complete) = s.api.game_icons(&ids).await;
    for g in sorts.iter_mut().flat_map(|s| s.games.iter_mut()) {
        g.icon_url = icons.get(&g.universe_id).cloned();
    }
    // Only a full answer is kept: without lists or some icons, the next visit asks again (as `game_info`).
    if !sorts.is_empty() && complete {
        let json = serde_json::to_string(&sorts).map_err(|e| AppError::Internal(e.to_string()))?;
        s.db.cache_put(KEY, &json, now_ms())?;
    }
    Ok(sorts)
}

/// A game's details panel: its numbers, votes, passes and badges. Cached for
/// `settings.cache_minutes` (key `gamestats:<universe_id>`), only when every part answered. No
/// cookie. `NotFound` when Roblox knows no such game.
#[tauri::command]
pub async fn game_stats(s: State<'_, App>, universe_id: i64) -> Result<GameStats> {
    let key = format!("gamestats:{universe_id}");
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    if let Some((json, _)) = s.db.cache_get(&key, ttl, now_ms())?
        && let Ok(stats) = serde_json::from_str::<GameStats>(&json).inspect_err(|e| log::debug!("cached game stats {universe_id} unreadable: {e}"))
    {
        return Ok(stats);
    }
    let one = [universe_id];
    let (game, votes, passes, badges, age, archived, places) = tokio::join!(
        s.api.games(&one),
        s.api.game_votes(universe_id),
        s.api.game_passes(universe_id),
        s.api.game_badges(universe_id),
        s.api.age_rating(universe_id),
        s.api.universe_archived(universe_id),
        s.api.universe_places(universe_id)
    );
    let g = game?.into_iter().find(|g| g.universe_id == universe_id).ok_or(AppError::NotFound)?;
    let part = |what: &str, e: &AppError| log::info!("game {universe_id}: {what} not loaded: {e}");
    let votes = votes.inspect_err(|e| part("votes", e)).ok();
    let passes = passes.inspect_err(|e| part("passes", e)).ok();
    let badges = badges.inspect_err(|e| part("badges", e)).ok();
    let age = age.inspect_err(|e| part("age rating", e)).ok();
    // After the game row: only it says which group made it (7 calls a minute, hence the cache).
    let group_members = match g.group_id {
        // Not waited for long: past its 7 a minute the window would hold the whole panel back.
        Some(id) => match tokio::time::timeout(std::time::Duration::from_secs(3), s.api.group_members(id)).await {
            Ok(r) => r.inspect_err(|e| part("group", e)).ok().flatten(),
            Err(_) => None,
        },
        None => None,
    };
    let complete = votes.as_ref().is_some_and(Option::is_some)
        && passes.as_ref().is_some_and(|l| l.complete)
        && badges.as_ref().is_some_and(|l| l.complete)
        && age.is_some();
    let votes = votes.flatten();
    let stats = GameStats {
        universe_id,
        playing: g.playing,
        visits: g.visits,
        favourites: g.favourites,
        max_players: g.max_players,
        created: g.created,
        updated: g.updated,
        genre: g.genre,
        subgenre: g.subgenre,
        up_votes: votes.map(|v| v.0),
        down_votes: votes.map(|v| v.1),
        more_passes: passes.as_ref().is_some_and(|l| l.more),
        more_badges: badges.as_ref().is_some_and(|l| l.more),
        passes: passes.map(|l| l.items),
        badges: badges.map(|l| l.items),
        age_rating: age.flatten(),
        avatar_type: g.avatar_type,
        copying: g.copying,
        places: places.inspect_err(|e| part("places", e)).ok().filter(|l| !l.more).map(|l| l.items.len() as i64),
        servers: servers_estimate(g.playing, g.max_players),
        group_members,
        archived: archived.inspect_err(|e| part("universe", e)).ok().flatten(),
    };
    // A part missing or cut short is asked for again next time (as `games_popular`).
    if complete {
        let json = serde_json::to_string(&stats).map_err(|e| AppError::Internal(e.to_string()))?;
        s.db.cache_put(&key, &json, now_ms())?;
    }
    Ok(stats)
}

/// About how many servers `playing` players fill (rounded up); None when the size is unknown.
pub(super) fn servers_estimate(playing: i64, max_players: i32) -> Option<i64> {
    let size = i64::from(max_players);
    (size > 0).then(|| (playing.max(0) + size - 1) / size)
}

/// A player's profile for Browse's player details: who they are, their friends and followers,
/// groups, Roblox badges and games (no cookie; cached `player:<user_id>` for
/// `settings.cache_minutes`, only when every part answered), and where they are now, asked each
/// time as `account_id` (the Browse account: Roblox tells a friend more).
#[tauri::command]
pub async fn player_stats(s: State<'_, App>, account_id: i64, user_id: i64) -> Result<PlayerStats> {
    if user_id <= 0 {
        return Err(AppError::NotFound);
    }
    let cookie = stored_cookie(&s, account_id).inspect_err(|e| log::debug!("player {user_id}: no cookie for presence: {e}")).ok();
    let presence = async {
        let c = cookie.as_ref()?;
        let p = s.api.presence(account_id, c, &[user_id]).await.inspect_err(|e| log::debug!("player {user_id}: presence not loaded: {e}")).ok()?;
        p.into_iter().find(|p| p.user_id == user_id).map(|p| PlayerPresence {
            kind: p.user_presence_type,
            place: p.last_location.filter(|l| p.user_presence_type == 2 && !l.is_empty()),
        })
    };
    let key = format!("player:{user_id}");
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    if let Some((json, _)) = s.db.cache_get(&key, ttl, now_ms())?
        && let Ok(mut stats) = serde_json::from_str::<PlayerStats>(&json).inspect_err(|e| log::debug!("cached player {user_id} unreadable: {e}"))
    {
        stats.presence = presence.await;
        return Ok(stats);
    }
    let one = [user_id];
    let (user, counts, groups, badges, games, headshot, presence) = tokio::join!(
        // Anonymous: a profile is public, and the Browse account's cookie may be dead.
        s.api.user_details(0, None, user_id),
        s.api.social_counts(user_id),
        s.api.user_groups(user_id),
        s.api.roblox_badges(user_id),
        s.api.user_games(user_id),
        s.api.headshots(&one),
        presence
    );
    let u = user?;
    let part = |what: &str, e: &AppError| log::info!("player {user_id}: {what} not loaded: {e}");
    let counts = counts.inspect_err(|e| part("counts", e)).ok();
    let groups = groups.inspect_err(|e| part("groups", e)).ok();
    let badges = badges.inspect_err(|e| part("badges", e)).ok();
    let games = games.inspect_err(|e| part("games", e)).ok();
    let headshot_url = headshot.inspect_err(|e| part("headshot", e)).ok().and_then(|mut h| h.remove(&user_id));
    let complete = counts.is_some() && groups.is_some() && badges.is_some() && games.as_ref().is_some_and(|l| l.complete);
    let mut stats = PlayerStats {
        user_id,
        name: u.name,
        display_name: u.display_name,
        verified: u.has_verified_badge,
        banned: u.is_banned,
        created: u.created,
        headshot_url,
        friends: counts.map(|c| c.friends),
        followers: counts.map(|c| c.followers),
        following: counts.map(|c| c.following),
        presence: None,
        groups,
        badges,
        more_games: games.as_ref().is_some_and(|l| l.more),
        games: games.map(|l| l.items),
    };
    if complete {
        let json = serde_json::to_string(&stats).map_err(|e| AppError::Internal(e.to_string()))?;
        s.db.cache_put(&key, &json, now_ms())?;
    }
    stats.presence = presence;
    Ok(stats)
}

/// A player's limiteds for Browse's player details, read as `account_id` (the Browse account):
/// the count kept from less than `settings.cache_minutes` ago, else (or with `refresh`) a new one,
/// as `account_value` counts (same key `value:<user_id>`: one of your own accounts shares it).
/// A hidden inventory is `private`, and nothing is kept.
#[tauri::command]
pub async fn player_value(app: AppHandle, s: State<'_, App>, account_id: i64, user_id: i64, refresh: bool) -> Result<PlayerValue> {
    if user_id <= 0 {
        return Err(AppError::NotFound);
    }
    let ttl = s.db.settings()?.cache_minutes as i64 * 60_000;
    let fresh = if refresh { None } else { kept_holdings(&s, user_id, ttl)? };
    let counted = fresh.is_none();
    let held = match fresh {
        Some(h) => h,
        None => {
            let cookie = stored_cookie(&s, account_id)?;
            // Opening a profile never queues behind another count (Count again does).
            match count_limiteds(&s, account_id, &cookie, user_id, refresh, || true).await {
                Ok(Some(h)) => h,
                Ok(None) => match kept_holdings(&s, user_id, i64::MAX / 2)? {
                    Some(h) => h,
                    None => return Ok(PlayerValue { private: false, busy: true, value: None }),
                },
                Err(e) if crate::roblox_api::is_private_inventory(&e) => return Ok(PlayerValue { private: true, busy: false, value: None }),
                Err(e) => {
                    record_cookie_error(&app, &s, account_id, &e)?;
                    return Err(e);
                }
            }
        }
    };
    let rolimons = if s.db.settings()?.rolimons_values { crate::rolimons::items(&s.db, now_ms(), counted).await } else { None };
    Ok(PlayerValue { private: false, busy: false, value: Some(value_of(&held, rolimons.as_deref())) })
}

/// What `account_value` keeps per account (key `value:<user_id>`): what it holds, not what it's
/// worth, so Rolimons values come and go with their setting without a recount.
#[derive(Serialize, Deserialize)]
pub(super) struct Holdings {
    pub(super) fetched_at: i64,
    /// Stopped at the page cap: more copies than were read.
    pub(super) partial: bool,
    pub(super) items: Vec<Holding>,
}

/// One count at a time, whichever view starts it: Roblox throttles inventory hard.
static COUNTING: std::sync::LazyLock<tokio::sync::Mutex<()>> = std::sync::LazyLock::new(Default::default);

/// The count kept for `user_id`, if younger than `max_age` ms.
fn kept_holdings(s: &App, user_id: i64, max_age: i64) -> Result<Option<Holdings>> {
    let Some((json, _)) = s.db.cache_get(&format!("value:{user_id}"), max_age, now_ms())? else { return Ok(None) };
    Ok(serde_json::from_str(&json).inspect_err(|e| log::debug!("kept limiteds of user {user_id} unreadable: {e}")).ok())
}

/// Counts `user_id`'s limiteds now as `account_id` (its cookie; one count at a time: `wait` for
/// one running, else None). One cut short by Roblox gives way to the count kept before it; else
/// the new one is kept when `keep()` still says so (a cut-short one too, when it's all there is:
/// marked partial).
async fn count_limiteds(s: &App, account_id: i64, cookie: &Secret, user_id: i64, wait: bool, keep: impl Fn() -> bool) -> Result<Option<Holdings>> {
    let _one = if wait {
        COUNTING.lock().await
    } else {
        match COUNTING.try_lock() {
            Ok(g) => g,
            Err(_) => return Ok(None),
        }
    };
    let list = s.api.collectibles(account_id, cookie, user_id).await?;
    if !list.complete
        && let Some(old) = kept_holdings(s, user_id, i64::MAX / 2)?
    {
        log::info!("user {user_id}: count cut short, the last one stays");
        return Ok(Some(old));
    }
    let held = Holdings { fetched_at: now_ms(), partial: list.more, items: list.items };
    if keep() {
        let json = serde_json::to_string(&held).map_err(|e| AppError::Internal(e.to_string()))?;
        s.db.cache_put(&format!("value:{user_id}"), &json, held.fetched_at)?;
    }
    Ok(Some(held))
}

/// The account's limiteds as last counted (None: never), or, with `refresh`, counted now: its
/// whole inventory read with its own cookie, a page a second (`Client::collectibles`), one count
/// at a time. One cut short by Roblox gives way to the count kept before it (its own `fetched_at`
/// says it's older), or, with none, is kept and shown as partial. With `settings.rolimons_values` on, Rolimons' values are added (their list is
/// downloaded only by a count). Without `refresh` nothing is sent anywhere.
#[tauri::command]
pub async fn account_value(app: AppHandle, s: State<'_, App>, id: i64, refresh: bool) -> Result<Option<AccountValue>> {
    let a = s.db.account(id)?;
    let held = if refresh {
        let cookie = stored_cookie(&s, id)?;
        // Not kept if the account was removed while it was counted: nothing of it comes back.
        let still_here = || s.db.account(id).is_ok_and(|now| now.user_id == a.user_id);
        match count_limiteds(&s, id, &cookie, a.user_id, true, still_here).await {
            Ok(Some(h)) => h,
            // Never: a count that waits always counts.
            Ok(None) => return Ok(None),
            Err(e) => {
                record_cookie_error(&app, &s, id, &e)?;
                return Err(e);
            }
        }
    } else {
        let Some(h) = kept_holdings(&s, a.user_id, i64::MAX / 2)? else { return Ok(None) };
        h
    };
    let rolimons = if s.db.settings()?.rolimons_values { crate::rolimons::items(&s.db, now_ms(), refresh).await } else { None };
    Ok(Some(value_of(&held, rolimons.as_deref())))
}

/// Limiteds shown at most (`AccountValue::top`).
pub(super) const TOP_ITEMS: usize = 10;

/// What `held` is worth (pure): RAP of every copy and, with Rolimons' list, each copy at its value
/// (its RAP when Rolimons doesn't value it), and the most valuable items.
pub(super) fn value_of(held: &Holdings, rolimons: Option<&crate::rolimons::Items>) -> AccountValue {
    let mut items: Vec<LimitedItem> = held
        .items
        .iter()
        .map(|h| LimitedItem {
            asset_id: h.asset_id,
            name: h.name.clone(),
            copies: h.copies,
            rap: h.rap,
            rolimons: rolimons.and_then(|r| r.get(&h.asset_id)).cloned(),
        })
        .collect();
    let worth = |i: &LimitedItem| i.rolimons.as_ref().and_then(|r| r.value).unwrap_or(i.rap);
    let total = |each: &dyn Fn(&LimitedItem) -> i64| items.iter().map(|i| each(i).saturating_mul(i64::from(i.copies))).fold(0i64, i64::saturating_add);
    let (rap, value) = (total(&|i| i.rap), rolimons.map(|_| total(&worth)));
    let count = items.iter().map(|i| i.copies).fold(0u32, u32::saturating_add);
    items.sort_by(|a, b| worth(b).cmp(&worth(a)).then(b.copies.cmp(&a.copies)).then_with(|| a.name.cmp(&b.name)));
    items.truncate(TOP_ITEMS);
    AccountValue { count, rap, value, top: items, partial: held.partial, fetched_at: held.fetched_at }
}

pub(super) fn game_info_of(place_id: i64, g: GameDetails, icon_url: Option<String>) -> GameInfo {
    GameInfo {
        place_id,
        universe_id: g.universe_id,
        root_place_id: g.root_place_id,
        name: g.name,
        creator: g.creator,
        playing: g.playing,
        visits: g.visits,
        max_players: g.max_players,
        icon_url,
        private_servers: g.private_servers,
    }
}

/// The place a target leads to, for the server browser: its own place, a universe's root
/// place, or where a share link points (resolved with `account_id`'s cookie, which share links
/// need). `Invalid` for targets without a game (a user to follow).
#[tauri::command]
pub async fn target_place(app: AppHandle, s: State<'_, App>, target: LaunchTarget, account_id: Option<i64>) -> Result<i64> {
    let no_game = || AppError::Invalid(tr!("That link doesn't lead to a game."));
    match &target {
        LaunchTarget::Place { place_id, .. }
        | LaunchTarget::Server { place_id, .. }
        | LaunchTarget::PrivateLink { place_id, .. }
        | LaunchTarget::PrivateAccess { place_id, .. } => Ok(*place_id),
        LaunchTarget::Universe { universe_id } => crate::launcher::root_place(&s.api, *universe_id).await,
        LaunchTarget::ShareLink { .. } | LaunchTarget::ShareLinkV2 { .. } => {
            let id = account_id.ok_or_else(|| AppError::Invalid(tr!("Pick an account first: share links open as an account.")))?;
            let cookie = stored_cookie(&s, id)?;
            match crate::launcher::resolve(&s.api, id, &cookie, &target).await {
                Ok((join, _)) => join.place_id().ok_or_else(no_game),
                Err(e) => {
                    record_cookie_error(&app, &s, id, &e)?;
                    Err(e)
                }
            }
        }
        LaunchTarget::FollowUser { .. } => Err(no_game()),
    }
}

/// One page of the place's private servers as `account_id` sees them (its cookie; joinable ones
/// carry an access code). `Locked` when the vault is locked.
#[tauri::command]
pub async fn private_servers_list(
    app: AppHandle,
    s: State<'_, App>,
    place_id: i64,
    account_id: i64,
    cursor: Option<String>,
) -> Result<PrivateServerPage> {
    let cookie = stored_cookie(&s, account_id)?;
    let page = s.api.private_servers(account_id, &cookie, place_id, cursor.as_deref()).await;
    if let Err(e) = &page {
        record_cookie_error(&app, &s, account_id, e)?;
    }
    page
}

/// One page of a place's public servers (`cursor` from the previous page). With `account_id`,
/// asked with that account's cookie (needed for Recommended / BestLatency; a guest gets 3
/// requests a minute). `limit` is 10, 25, 50 or 100.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // one per IPC argument
pub async fn servers_list(
    app: AppHandle,
    s: State<'_, App>,
    place_id: i64,
    order: ServerOrder,
    exclude_full: bool,
    limit: u8,
    cursor: Option<String>,
    account_id: Option<i64>,
) -> Result<ServerPage> {
    let cookie = account_id.map(|id| stored_cookie(&s, id)).transpose()?;
    let id = account_id.unwrap_or(0);
    let page = s.api.servers_public(id, cookie.as_ref(), place_id, order, exclude_full, limit, cursor.as_deref()).await;
    if let (Err(e), Some(id)) = (&page, account_id) {
        record_cookie_error(&app, &s, id, e)?;
    }
    page
}

/// A failed call on `account_id`'s private server: a dead cookie is recorded on the account, and
/// a plain 403 means the account isn't the server's owner.
fn owner_error(app: &AppHandle, s: &App, account_id: i64, e: AppError) -> AppError {
    if matches!(e, AppError::Challenge) {
        return action_challenge();
    }
    match record_cookie_error(app, s, account_id, &e) {
        Err(stored) => stored,
        Ok(_) if e.is_forbidden() => AppError::Invalid(tr!("Only the owner's account can change this.")),
        Ok(_) => e,
    }
}

/// A private server's settings, read as its owner `account_id`.
#[tauri::command]
pub async fn private_server_get(app: AppHandle, s: State<'_, App>, account_id: i64, vip_server_id: i64) -> Result<PrivateServerSettings> {
    unlocked(&s)?;
    let cookie = stored_cookie(&s, account_id)?;
    s.api.vip_server(account_id, &cookie, vip_server_id).await.map_err(|e| owner_error(&app, &s, account_id, e))
}

/// Changes the set parts of `patch` as the owner `account_id`, then returns the settings anew.
#[tauri::command]
pub async fn private_server_update(
    app: AppHandle,
    s: State<'_, App>,
    account_id: i64,
    vip_server_id: i64,
    patch: PrivateServerPatch,
) -> Result<PrivateServerSettings> {
    unlocked(&s)?;
    let cookie = stored_cookie(&s, account_id)?;
    let r = async {
        s.api.vip_server_update(account_id, &cookie, vip_server_id, &patch).await?;
        s.api.vip_server(account_id, &cookie, vip_server_id).await
    };
    r.await.map_err(|e| owner_error(&app, &s, account_id, e))
}

/// Turns auto-renew on (spends `price` Robux a month, paid by `account_id`) or off. `price` is
/// the one the owner confirmed, from `private_server_get`.
#[tauri::command]
pub async fn private_server_renew(
    app: AppHandle,
    s: State<'_, App>,
    account_id: i64,
    vip_server_id: i64,
    on: bool,
    price: i64,
) -> Result<PrivateServerSettings> {
    unlocked(&s)?;
    // Renewing spends every month; turning it off is always allowed.
    if on && s.db.settings()?.lock_purchases {
        return Err(AppError::Invalid(tr!("Purchases are locked. Turn off Lock purchases in Settings, under Security, to buy this.")));
    }
    let cookie = stored_cookie(&s, account_id)?;
    let r = async {
        s.api.vip_server_subscription(account_id, &cookie, vip_server_id, on, price).await?;
        s.api.vip_server(account_id, &cookie, vip_server_id).await
    };
    r.await.map_err(|e| owner_error(&app, &s, account_id, e))
}

/// Buys a private server (spends Robux, paid by `buy.account_id`). The new server shows up in the
/// place's private server list.
#[tauri::command]
pub async fn private_server_buy(app: AppHandle, s: State<'_, App>, buy: PrivateServerBuy) -> Result<()> {
    unlocked(&s)?;
    if s.db.settings()?.lock_purchases {
        return Err(AppError::Invalid(tr!("Purchases are locked. Turn off Lock purchases in Settings, under Security, to buy this.")));
    }
    let id = buy.account_id;
    let cookie = stored_cookie(&s, id)?;
    let r = s.api.vip_server_buy(id, &cookie, buy.universe_id, &buy.name, buy.expected_price, &buy.idempotency_key).await;
    // Not `owner_error`: there is no owner yet, so a 403 here is some other refusal.
    match r {
        Err(AppError::Challenge) => Err(action_challenge()),
        Err(e) => {
            record_cookie_error(&app, &s, id, &e)?;
            Err(e)
        }
        ok => ok,
    }
}

/// A challenge on one Robux or settings action is that action's (like befriending's), so the
/// account isn't marked Challenged and stays usable.
fn action_challenge() -> AppError {
    AppError::Invalid(tr!("Roblox wants a verification for this: do it on roblox.com, then try again."))
}
