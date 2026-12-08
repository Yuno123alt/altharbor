//! The one typed client for every Roblox web API AltHarbor uses.
//!
//! - One `reqwest::Client`, no cookie jar: `.ROBLOSECURITY` is set per request.
//! - CSRF: the real request is sent with the cached token for that account; a 403 carrying
//!   `x-csrf-token` stores the new token and retries once (any host).
//! - Rate limits: per-route next-slot throttle fed by `x-ratelimit-*`; 429 waits for
//!   `x-ratelimit-reset` (not `retry-after`), exponential backoff from 1 s, max 3 tries.
//! - Cookie rotation: a `Set-Cookie: .ROBLOSECURITY=` on any response goes to the sink
//!   (stored accounts) and is returned to the caller.
//! - Errors: 401 → `CookieInvalid` (`9002/2` → `BoundSessionRequired`), 403 with
//!   `rblx-challenge-*` → `Challenge`, exhausted 429 → `RateLimited`, else `Roblox(..)`.

pub mod endpoints;
#[cfg(test)]
mod tests;
pub mod types;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, COOKIE, HeaderMap, HeaderValue, ORIGIN, REFERER, RETRY_AFTER, SET_COOKIE};
use reqwest::{Method, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::error::{AppError, Result};
use crate::vault::Secret;
use types::{
    AgeRecommendation, AuthenticatedUser, BadgePage, CollectiblePage, Data, FriendOnline, FriendStatus, FriendStatusRow, Game, GameDetails, GroupRoleRow,
    GroupRow, Holding, IdPage, Listed, PassPage, Presences, PrivateServerList, Profiles, RobloxBadgeRow, ServerList, ShareLinkResolution, ShareLinkV2,
    SocialCounts, Thumbnails, TwoStepConfig, UniverseRow, UserDetails, UserGamePage, UserPresence, VipServerResponse, VoteRow,
};

mod users;
mod games;
mod private_servers;
mod helpers;

pub use helpers::*;

/// Called with `(account_id, new cookie)` when Roblox rotates a stored account's cookie.
pub type RotationSink = Arc<dyn Fn(i64, Secret) + Send + Sync>;

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36";
const MAX_ATTEMPTS: u32 = 3;
const CSRF: &str = "x-csrf-token";
const CHALLENGE: &str = "rblx-challenge-id";
/// The response header that carries a launch ticket (a secret).
const TICKET_HEADER: &str = "rbx-authentication-ticket";
const HEADSHOT_RETRIES: u32 = 5;
#[cfg(not(test))]
const HEADSHOT_STEP: Duration = Duration::from_millis(500);
#[cfg(test)]
const HEADSHOT_STEP: Duration = Duration::from_millis(1);
/// Pages read of a game's passes or badges (100 each): a game with more shows the first 500.
const MAX_LIST_PAGES: usize = 5;
/// Pages read of an account's limiteds (100 copies each).
const MAX_INVENTORY_PAGES: usize = 50;
/// Between inventory pages: Roblox throttles inventory hard.
#[cfg(not(test))]
const PAGE_GAP: Duration = Duration::from_secs(1);
#[cfg(test)]
const PAGE_GAP: Duration = Duration::from_millis(1);
/// 2-step `mediaType` names by enum value.
const MEDIA_TYPES: [&str; 8] =
    ["Email", "SMS", "Authenticator", "RecoveryCode", "SecurityKey", "CrossDevice", "Password", "Passkey"];

/// Headers, body and the rotated cookie (if any) of a 2xx answer.
type Reply = (HeaderMap, Vec<u8>, Option<Secret>);

/// What a route's last answer said about its rate-limit window.
struct Window {
    remaining: u64,
    reset_at: Instant,
}

pub struct Client {
    http: std::result::Result<reqwest::Client, String>,
    on_rotate: RotationSink,
    /// Replaces scheme and host of every URL (tests).
    base: Option<String>,
    csrf: Mutex<HashMap<i64, String>>,
    windows: Mutex<HashMap<&'static str, Window>>,
}

impl Client {
    pub fn new(on_rotate: RotationSink) -> Client {
        Client::with_base(on_rotate, None)
    }

    fn with_base(on_rotate: RotationSink, base: Option<String>) -> Client {
        let accept = HeaderValue::from_static("application/json, text/plain, */*");
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(HeaderMap::from_iter([(ACCEPT, accept)]))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.without_url().to_string())
            .inspect_err(|e| log::error!("Roblox http client unavailable: {e}"));
        Client { http, on_rotate, base, csrf: Mutex::default(), windows: Mutex::default() }
    }

    /// A GET whose JSON answer is `T`.
    async fn get<T: DeserializeOwned>(
        &self,
        route: &'static str,
        url: &str,
        account_id: i64,
        cookie: Option<&Secret>,
    ) -> Result<T> {
        let (_, body, _) = self.request(Method::GET, route, url, None, account_id, cookie).await?;
        json(&body)
    }

    /// `GET auth.roblox.com/v1/client-assertion/` → the whole JSON answer (`{clientAssertion}`),
    /// sent as the body of the ticket request. Callers ignore failures, as the website does.
    pub async fn client_assertion(&self, account_id: i64, cookie: &Secret) -> Result<Value> {
        let url = endpoints::CLIENT_ASSERTION;
        self.get(url, url, account_id, Some(cookie)).await
    }

    /// `POST auth.roblox.com/v1/authentication-ticket/` (JSON body = the assertion, or `{}`),
    /// with Referer/Origin www.roblox.com; the ticket is the `rbx-authentication-ticket`
    /// response header (missing → `Roblox("no ticket")`). Fetched right before each launch.
    pub async fn authentication_ticket(&self, account_id: i64, cookie: &Secret, assertion: Option<&Value>) -> Result<Secret> {
        let (url, empty) = (endpoints::AUTH_TICKET, Value::Object(Default::default()));
        let body = assertion.unwrap_or(&empty);
        let (headers, _, _) = self.request(Method::POST, url, url, Some(body), account_id, Some(cookie)).await?;
        let ticket = headers.get(TICKET_HEADER).and_then(|v| v.to_str().ok()).filter(|t| !t.is_empty());
        if ticket.is_none() {
            log::warn!("account {account_id}: auth ticket header missing or unreadable");
        }
        ticket.map(Secret::new).ok_or_else(|| AppError::Roblox("no ticket".into()))
    }

    /// `POST apis.roblox.com/sharelinks/v1/resolve-link {linkId, linkType}` (cookie + CSRF).
    /// The answer has one `*Data` object per link type; see types::ShareLinkResolution.
    pub async fn resolve_share_link(&self, account_id: i64, cookie: &Secret, code: &str, link_type: &str) -> Result<ShareLinkResolution> {
        let (url, body) = (endpoints::SHARE_LINK, serde_json::json!({ "linkId": code, "linkType": link_type }));
        let (_, bytes, _) = self.request(Method::POST, url, url, Some(&body), account_id, Some(cookie)).await?;
        json(&bytes)
    }

    /// `POST apis.roblox.com/deeplinks/v2/resolve {linkId}` (cookie + CSRF) for `?v=v2` links.
    pub async fn resolve_share_link_v2(&self, account_id: i64, cookie: &Secret, code: &str) -> Result<ShareLinkV2> {
        let (url, body) = (endpoints::SHARE_LINK_V2, serde_json::json!({ "linkId": code }));
        let (_, bytes, _) = self.request(Method::POST, url, url, Some(&body), account_id, Some(cookie)).await?;
        json(&bytes)
    }

    /// `GET games.roblox.com/v1/games?universeIds=<csv ≤50>` (no cookie) → universe id →
    /// (root place id, game name). Unknown universes are absent.
    pub async fn universe_root_places(&self, universe_ids: &[i64]) -> Result<HashMap<i64, (i64, String)>> {
        Ok(self.games(universe_ids).await?.into_iter().map(|g| (g.universe_id, (g.root_place_id, g.name))).collect())
    }

    /// `POST users.roblox.com/v1/usernames/users {usernames ≤200, excludeBannedUsers:true}`
    /// (no cookie). Matches previous usernames too; unknown names are absent.
    pub async fn users_by_name(&self, names: &[String]) -> Result<Vec<AuthenticatedUser>> {
        let (url, mut out) = (endpoints::USERS_BY_NAME, Vec::new());
        for chunk in names.chunks(200) {
            let body = serde_json::json!({ "usernames": chunk, "excludeBannedUsers": true });
            let (_, bytes, _) = self.request(Method::POST, url, url, Some(&body), 0, None).await?;
            out.extend(json::<Data<AuthenticatedUser>>(&bytes)?.data);
        }
        Ok(out)
    }

    /// `GET friends.roblox.com/v1/users/{id}/friends/online` with the account's cookie:
    /// friends online right now with their presence (PascalCase `UserPresenceType` string,
    /// `gameInstanceId`).
    pub async fn friends_online(&self, account_id: i64, cookie: &Secret, user_id: i64) -> Result<Vec<FriendOnline>> {
        let url = endpoints::fill(endpoints::FRIENDS_ONLINE, user_id);
        Ok(self.get::<Data<FriendOnline>>(endpoints::FRIENDS_ONLINE, &url, account_id, Some(cookie)).await?.data)
    }

    /// `GET friends.roblox.com/v1/users/{id}/friends/statuses?userIds=<csv>` with the account's
    /// cookie: how `user_id` stands with each of `ids` (≤50 per call; Roblox has a "too many
    /// ids" error with no stated limit). Ids missing from the answer are absent.
    pub async fn friend_statuses(
        &self,
        account_id: i64,
        cookie: &Secret,
        user_id: i64,
        ids: &[i64],
    ) -> Result<HashMap<i64, FriendStatus>> {
        let route = endpoints::FRIEND_STATUSES;
        let mut out = HashMap::new();
        for chunk in valid_ids(ids).chunks(50) {
            let url = format!("{}?userIds={}", endpoints::fill(route, user_id), csv(chunk));
            let page: Data<FriendStatusRow> = self.get(route, &url, account_id, Some(cookie)).await?;
            out.extend(page.data.iter().map(|r| (r.id, FriendStatus::of(&r.status))));
        }
        Ok(out)
    }

    /// `POST friends.roblox.com/v1/users/{target}/request-friendship` (cookie + CSRF). A captcha
    /// comes back as `Challenge`; it is never solved here.
    // shortcut: body `{}` (the endpoint left the public spec), send the website's body if Roblox starts refusing it.
    pub async fn request_friendship(&self, account_id: i64, cookie: &Secret, target: i64) -> Result<()> {
        let (route, body) = (endpoints::REQUEST_FRIENDSHIP, Value::Object(Default::default()));
        let url = endpoints::fill(route, target);
        self.request(Method::POST, route, &url, Some(&body), account_id, Some(cookie)).await.map(|_| ())
    }

    /// `POST friends.roblox.com/v1/users/{requester}/accept-friend-request` (cookie + CSRF).
    pub async fn accept_friend(&self, account_id: i64, cookie: &Secret, requester: i64) -> Result<()> {
        // `{}` rather than no body: a bodyless POST may go out without Content-Length (411).
        let (route, body) = (endpoints::ACCEPT_FRIEND, Value::Object(Default::default()));
        let url = endpoints::fill(route, requester);
        self.request(Method::POST, route, &url, Some(&body), account_id, Some(cookie)).await.map(|_| ())
    }

    /// A group's member count (`GROUP`, no cookie).
    pub async fn group_members(&self, group_id: i64) -> Result<Option<i64>> {
        let route = endpoints::GROUP;
        Ok(self.get::<GroupRow>(route, &endpoints::fill(route, group_id), 0, None).await?.member_count)
    }

    /// The groups a player is in, with their role (`USER_GROUPS`, no cookie), biggest first.
    pub async fn user_groups(&self, user_id: i64) -> Result<Vec<crate::model::PlayerGroup>> {
        let route = endpoints::USER_GROUPS;
        let rows: Data<GroupRoleRow> = self.get(route, &endpoints::fill(route, user_id), 0, None).await?;
        let mut out: Vec<_> = rows
            .data
            .into_iter()
            .filter_map(|r| {
                let (g, role) = (r.group?, r.role.unwrap_or_default());
                Some(crate::model::PlayerGroup {
                    id: g.id?,
                    name: g.name.unwrap_or_default(),
                    role: role.name.unwrap_or_default(),
                    members: g.member_count.unwrap_or(0),
                })
            })
            .collect();
        out.sort_by_key(|g| std::cmp::Reverse(g.members));
        Ok(out)
    }

    /// The Roblox badges a player holds (`ROBLOX_BADGES`, no cookie; a bare array).
    pub async fn roblox_badges(&self, user_id: i64) -> Result<Vec<crate::model::RobloxBadge>> {
        let route = endpoints::ROBLOX_BADGES;
        let rows: Vec<RobloxBadgeRow> = self.get(route, &endpoints::fill(route, user_id), 0, None).await?;
        Ok(rows
            .into_iter()
            .filter_map(|b| {
                Some(crate::model::RobloxBadge {
                    id: b.id?,
                    name: b.name.unwrap_or_default(),
                    image_url: b.image_url.filter(|u| is_rbxcdn(u)),
                })
            })
            .collect())
    }

    /// The public games a player made (`USER_GAMES`, no cookie; ≤2 pages of 50), newest first.
    pub async fn user_games(&self, user_id: i64) -> Result<Listed<crate::model::PlayerGame>> {
        let route = endpoints::USER_GAMES;
        paged("player games", 2, Duration::ZERO, |cursor| {
            let url = with_cursor(endpoints::fill(route, user_id), cursor);
            async move {
                let page: UserGamePage = self.get(route, &url, 0, None).await?;
                let rows = page.data.unwrap_or_default().into_iter().filter_map(|g| {
                    Some(crate::model::PlayerGame {
                        universe_id: g.id?,
                        place_id: g.root_place?.id?,
                        name: g.name.unwrap_or_default(),
                        visits: g.place_visits.unwrap_or(0),
                    })
                });
                Ok((rows.collect(), page.next_page_cursor))
            }
        })
        .await
    }

    /// `user_id`'s limiteds (`COLLECTIBLES`) with the account's cookie, a page a second (≤50
    /// pages of 100 copies), copies of one item added up. A null RAP counts as 0.
    pub async fn collectibles(&self, account_id: i64, cookie: &Secret, user_id: i64) -> Result<Listed<Holding>> {
        let route = endpoints::COLLECTIBLES;
        let rows = paged("limiteds", MAX_INVENTORY_PAGES, PAGE_GAP, |cursor| {
            let url = with_cursor(endpoints::fill(route, user_id), cursor);
            async move {
                let page: CollectiblePage = self.get(route, &url, account_id, Some(cookie)).await?;
                Ok((page.data.unwrap_or_default(), page.next_page_cursor))
            }
        })
        .await?;
        let mut held: Vec<Holding> = Vec::new();
        let mut at: HashMap<i64, usize> = HashMap::new();
        for r in rows.items {
            let Some(asset_id) = r.asset_id else { continue };
            match at.get(&asset_id) {
                Some(&i) => held[i].copies += 1,
                None => {
                    at.insert(asset_id, held.len());
                    held.push(Holding { asset_id, name: r.name.unwrap_or_default(), copies: 1, rap: r.recent_average_price.unwrap_or(0).max(0) });
                }
            }
        }
        Ok(Listed { items: held, more: rows.more, complete: rows.complete })
    }

    /// `GET thumbnails.roblox.com/v1/places/gameicons?placeIds=..` (no cookie, `PLACE_ICONS`):
    /// place id → image URL for `Completed` icons (matched by `targetId`, not by order).
    pub async fn place_icons(&self, place_ids: &[i64]) -> Result<HashMap<i64, String>> {
        let mut out = HashMap::new();
        for chunk in valid_ids(place_ids).chunks(100) {
            let url = endpoints::fill(endpoints::PLACE_ICONS, csv(chunk));
            sort_thumbnails(self.get(endpoints::PLACE_ICONS, &url, 0, None).await?, &mut out);
        }
        Ok(out)
    }

    /// `GET clientsettingscdn.roblox.com/v2/client-version/WindowsPlayer` (no cookie) → the live
    /// `clientVersionUpload` (`version-` + 16 hex digits; anything else → `Roblox(..)`).
    pub async fn client_version(&self) -> Result<String> {
        let route = endpoints::CLIENT_VERSION;
        let (_, body, _) = self.request(Method::GET, route, route, None, 0, None).await?;
        client_version_of(&body)
    }

    /// `client_version` of a release channel (Roblox puts some PCs on a test channel).
    pub async fn client_version_on(&self, channel: &str) -> Result<String> {
        let url = format!("{}/channel/{channel}", endpoints::CLIENT_VERSION);
        let (_, body, _) = self.request(Method::GET, endpoints::CLIENT_VERSION, &url, None, 0, None).await?;
        client_version_of(&body)
    }

    /// Downloads `url` (no cookie, no redirects) in at most 5 minutes; refused when it is over
    /// `max` bytes (by `Content-Length` before, or while reading). `progress(received, total)`
    /// after each chunk.
    pub async fn download(&self, url: &str, max: u64, mut progress: impl FnMut(u64, Option<u64>)) -> Result<Vec<u8>> {
        let http = self.http.as_ref().map_err(|e| AppError::Internal(tr!("HTTP client unavailable: {why}", why = e)))?;
        let (url, _) = self.target(url)?;
        let mut resp = http.get(url).timeout(Duration::from_secs(300)).send().await.map_err(network)?;
        if !resp.status().is_success() {
            log::warn!("download: HTTP {}", resp.status().as_u16());
            return Err(AppError::Roblox(format!("download: HTTP {}", resp.status().as_u16())));
        }
        let too_big = || {
            log::warn!("download: over {max} bytes, refused");
            AppError::Roblox(format!("download over {} MB", max / 1_000_000))
        };
        let total = resp.content_length();
        if total.is_some_and(|t| t > max) {
            return Err(too_big());
        }
        let mut out = Vec::with_capacity(total.unwrap_or(0) as usize);
        while let Some(chunk) = resp.chunk().await.map_err(network)? {
            if (out.len() + chunk.len()) as u64 > max {
                return Err(too_big());
            }
            out.extend_from_slice(&chunk);
            progress(out.len() as u64, total);
        }
        Ok(out)
    }

    /// One API call with throttle, CSRF retry, 429 backoff and cookie rotation.
    /// `route` keys the throttle (one per endpoint, not per URL). No cookie: no `Cookie`
    /// header, CSRF cached as account 0, no rotation.
    async fn request(
        &self,
        method: Method,
        route: &'static str,
        url: &str,
        body: Option<&Value>,
        account_id: i64,
        cookie: Option<&Secret>,
    ) -> Result<Reply> {
        let account_id = if cookie.is_some() { account_id } else { 0 };
        let http = self.http.as_ref().map_err(|e| AppError::Internal(tr!("HTTP client unavailable: {why}", why = e)))?;
        let (url, web) = self.target(url)?;
        let (mut rotated, mut csrf_retried, mut attempts) = (None::<Secret>, false, 0);
        loop {
            self.wait_turn(route).await?;
            let current = rotated.as_ref().or(cookie);
            let mut req = http.request(method.clone(), url.clone());
            if let Some(current) = current {
                req = req.header(COOKIE, cookie_header(current)?);
            }
            if web {
                req = req.header(REFERER, endpoints::WWW).header(ORIGIN, endpoints::WEB_ORIGIN);
            }
            let token = lock(&self.csrf).get(&account_id).cloned();
            if (method != Method::GET || csrf_retried)
                && let Some(token) = token
            {
                req = req.header(CSRF, token);
            }
            if let Some(body) = body {
                req = req.json(body);
            }

            let mut resp = req.send().await.map_err(network)?;
            let (status, headers) = (resp.status(), resp.headers().clone());
            let limits = RateLimit::parse(&headers);
            if let (Some(remaining), Some(reset)) = (limits.remaining, limits.reset_secs()) {
                self.set_window(route, remaining, reset);
            }
            if let Some(current) = current
                && let Some(new) = rotated_cookie(&headers).filter(|new| new.expose() != current.expose())
            {
                if account_id != 0 {
                    log::debug!("account {account_id}: cookie rotated by Roblox");
                    (self.on_rotate)(account_id, new.clone());
                }
                rotated = Some(new);
            }
            // After the headers: a body that fails must not lose a rotated cookie.
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(network)? {
                if bytes.len() + chunk.len() > MAX_BODY {
                    return Err(AppError::Roblox(tr!("Roblox's answer was too large.")));
                }
                bytes.extend_from_slice(&chunk);
            }

            if status.is_success() {
                return Ok((headers, bytes, rotated));
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                attempts += 1;
                let wait = limits.reset.or(limits.retry_after).unwrap_or(1 << (attempts - 1)).max(1);
                self.set_window(route, 0, wait);
                if attempts >= MAX_ATTEMPTS || wait > MAX_WAIT_SECS {
                    log::warn!("rate limited on {route} {attempts} times, giving up");
                    return Err(AppError::RateLimited(wait));
                }
                log::info!("rate limited on {route}, retrying in {wait} s");
                continue;
            }
            if status == StatusCode::FORBIDDEN
                && !csrf_retried
                && !headers.contains_key(CHALLENGE)
                && let Some(token) = headers.get(CSRF).and_then(|v| v.to_str().ok())
            {
                lock(&self.csrf).insert(account_id, token.to_owned());
                csrf_retried = true;
                continue;
            }
            // The server list's "Guest users are not allowed." (Recommended / BestLatency).
            if route == endpoints::SERVERS_PUBLIC && status == StatusCode::BAD_REQUEST && error_code(&bytes) == Some((7, 0)) {
                return Err(AppError::Invalid(tr!(
                    "Pick an account to sort by Recommended or Best latency: Roblox only does that for a signed-in account."
                )));
            }
            let e = vip_refusal(route, status, &headers, &bytes).unwrap_or_else(|| classify(status, &headers, &bytes));
            log::warn!("{route}: HTTP {status}, code {:?}: {e}", error_code(&bytes));
            if status == StatusCode::FORBIDDEN {
                // Whose refusal it is (the API's or a CDN's page), without the body.
                let header = |name| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("-");
                log::warn!(
                    "{route}: 403 details: CSRF retried {csrf_retried}, x-csrf-token sent back {}, challenge {}, content-type {}, server {}",
                    headers.contains_key(CSRF),
                    headers.contains_key(CHALLENGE),
                    header("content-type"),
                    header("server"),
                );
            }
            return Err(e);
        }
    }

    /// The URL to call and whether it gets the website's `Referer` / `Origin`.
    fn target(&self, url: &str) -> Result<(Url, bool)> {
        let bad = |e: url::ParseError| {
            log::error!("bad Roblox URL: {e}");
            AppError::Internal("bad Roblox URL".into())
        };
        let mut u = Url::parse(url).map_err(bad)?;
        let web = matches!(u.host_str(), Some("auth.roblox.com" | "apis.roblox.com"));
        if let Some(base) = &self.base {
            u = Url::parse(&format!("{base}{}", &u[url::Position::BeforePath..])).map_err(bad)?;
        }
        Ok((u, web))
    }

    /// Waits while `route`'s window is used up, else takes one request from it.
    /// A longer wait than `MAX_WAIT_SECS` fails instead: callers hold launch locks.
    async fn wait_turn(&self, route: &'static str) -> Result<()> {
        loop {
            let wait = {
                let mut windows = lock(&self.windows);
                let now = Instant::now();
                match windows.get_mut(route) {
                    Some(w) if now < w.reset_at && w.remaining == 0 => w.reset_at - now,
                    Some(w) if now < w.reset_at => {
                        w.remaining -= 1;
                        return Ok(());
                    }
                    _ => return Ok(()),
                }
            };
            if wait.as_secs() > MAX_WAIT_SECS {
                return Err(AppError::RateLimited(wait.as_secs()));
            }
            tokio::time::sleep(wait).await;
        }
    }

    fn set_window(&self, route: &'static str, remaining: u64, reset_secs: u64) {
        // The value is whatever the header says; the longest real window is an hour.
        let reset_at = Instant::now() + Duration::from_secs(reset_secs.min(3600));
        lock(&self.windows).insert(route, Window { remaining, reset_at });
    }
}

/// The most a call waits for its rate-limit window before failing with `RateLimited`.
const MAX_WAIT_SECS: u64 = 60;
/// The largest answer read. Real ones are far smaller; a failed allocation would end the app.
const MAX_BODY: usize = 16 << 20;
const COOKIE_MARK: &str = "_|WARNING:-DO-NOT-SHARE-THIS.";

/// The `x-ratelimit-*` and `retry-after` headers of one answer.
#[derive(Debug, Default, PartialEq)]
struct RateLimit {
    /// Window length in seconds, the `w=` of `x-ratelimit-limit: 20, 20;w=60`.
    window: Option<u64>,
    remaining: Option<u64>,
    /// Seconds until the window resets.
    reset: Option<u64>,
    retry_after: Option<u64>,
}

impl RateLimit {
    fn parse(h: &HeaderMap) -> RateLimit {
        let get = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
        RateLimit {
            window: get("x-ratelimit-limit").and_then(|v| v.split_once("w=")).and_then(|(_, w)| first_number(w)),
            remaining: get("x-ratelimit-remaining").and_then(first_number),
            reset: get("x-ratelimit-reset").and_then(first_number),
            retry_after: get(RETRY_AFTER.as_str()).and_then(first_number),
        }
    }

    /// `x-ratelimit-reset`, else the next window boundary (Roblox aligns windows to the clock).
    fn reset_secs(&self) -> Option<u64> {
        self.reset.or_else(|| {
            let w = self.window.filter(|&w| w > 0)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(w - now % w)
        })
    }
}
