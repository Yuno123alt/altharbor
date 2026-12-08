//! Parsing and request helpers shared by the calls.

use super::*;

/// The leading integer of `"20, 20;w=60"`-style values.
pub(super) fn first_number(v: &str) -> Option<u64> {
    v.split([',', ';']).next()?.trim().parse().ok()
}

/// A new `.ROBLOSECURITY` among the `Set-Cookie` headers, last one wins. Deletions
/// (empty value, `Max-Age=0`, a 1970 expiry) are not a rotation.
pub(super) fn rotated_cookie(h: &HeaderMap) -> Option<Secret> {
    let parse = |v: &str| {
        let mut parts = v.split(';');
        let value = parts.next()?.trim().strip_prefix(".ROBLOSECURITY=")?.trim();
        // Only what is shaped like one may replace the stored cookie: "deleted" isn't.
        let deleted = !value.starts_with(COOKIE_MARK)
            || value.len() > 8192
            || !value.bytes().all(|b| b.is_ascii_graphic())
            || parts.any(|a| {
                let a = a.trim().to_ascii_lowercase();
                a == "max-age=0" || a.starts_with("max-age=-") || (a.starts_with("expires=") && a.contains("1970"))
            });
        (!deleted).then(|| Secret::new(value))
    };
    h.get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).filter_map(parse).next_back()
}

pub(super) fn cookie_header(cookie: &Secret) -> Result<HeaderValue> {
    let raw = Zeroizing::new(format!(".ROBLOSECURITY={}", cookie.expose()));
    let mut v = HeaderValue::from_str(&raw).map_err(|_| {
        log::warn!("cookie has bytes not allowed in a header");
        AppError::CookieInvalid
    })?;
    v.set_sensitive(true);
    Ok(v)
}

/// Maps a final non-2xx answer. Never quotes the body: it may echo what was sent.
pub(super) fn classify(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> AppError {
    match status {
        StatusCode::UNAUTHORIZED if error_code(body) == Some((9002, 2)) => AppError::BoundSessionRequired,
        StatusCode::UNAUTHORIZED => AppError::CookieInvalid,
        StatusCode::FORBIDDEN if headers.contains_key(CHALLENGE) => AppError::Challenge,
        s => AppError::Roblox(format!("HTTP {}", s.as_u16())),
    }
}

/// Roblox's own text for a refused private-server call (a wrong price, alts that aren't friends).
/// Unlike `classify` it quotes the body: these requests hold only a name, a price and user ids.
pub(super) fn vip_refusal(route: &str, status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Option<AppError> {
    let vip = [endpoints::VIP_SERVER, endpoints::VIP_SERVER_PERMISSIONS, endpoints::VIP_SERVER_SUBSCRIPTION, endpoints::VIP_SERVER_CREATE];
    if !vip.contains(&route) || !status.is_client_error() || status == StatusCode::UNAUTHORIZED || headers.contains_key(CHALLENGE) {
        return None;
    }
    // A 403 on the server itself means not the owner: left as "HTTP 403" for `owner_error` to word.
    if status == StatusCode::FORBIDDEN && (route == endpoints::VIP_SERVER || route == endpoints::VIP_SERVER_SUBSCRIPTION) {
        return None;
    }
    let message = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        let e = v.get("errors").and_then(|e| e.get(0)).unwrap_or(&v);
        let m: String = e.get("message")?.as_str()?.chars().filter(|c| !c.is_control()).take(200).collect();
        Some(m.trim().to_owned()).filter(|m| !m.is_empty())
    });
    match message {
        Some(why) => Some(AppError::Invalid(tr!("Roblox refused this: {why}", why = why))),
        None if route == endpoints::VIP_SERVER_CREATE => {
            Some(AppError::Invalid(tr!("Roblox refused the purchase and charged nothing: check the price on the game's page.")))
        }
        None => None,
    }
}

/// `(code, subcode)` of `{errors:[{..}]}` or a flat `{code, ..}` body. Bare strings,
/// `{Error: ..}` and empty bodies have none.
pub(super) fn error_code(body: &[u8]) -> Option<(i64, i64)> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let e = v.get("errors").and_then(|e| e.get(0)).unwrap_or(&v);
    Some((e.get("code")?.as_i64()?, e.get("subcode").and_then(Value::as_i64).unwrap_or(0)))
}

/// A transport error, named by host only (no path or query).
pub(super) fn network(e: reqwest::Error) -> AppError {
    let what = if e.is_timeout() {
        tr!("timed out")
    } else if e.is_connect() {
        tr!("could not connect")
    } else {
        tr!("connection failed")
    };
    let host = e.url().and_then(Url::host_str).map(str::to_owned);
    // The cause chain (TLS, DNS, refused...) without the URL.
    let e = e.without_url();
    let mut why = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        why.push_str(&format!(": {s}"));
        src = s.source();
    }
    log::warn!("Roblox request to {} failed: {why}", host.as_deref().unwrap_or("?"));
    match host {
        Some(host) => AppError::Network(format!("{what} ({host})")),
        None => AppError::Network(what),
    }
}

/// `clientVersionUpload` of a client-version answer, only when it is a plain version name.
pub(super) fn client_version_of(body: &[u8]) -> Result<String> {
    let v: String = field(json(body)?, "clientVersionUpload")?;
    if crate::launcher::update::is_version(&v) {
        Ok(v)
    } else {
        log::debug!("client version: unexpected clientVersionUpload {:?}", v.chars().take(64).collect::<String>());
        Err(unreadable())
    }
}

/// A private server's name, trimmed; empty is refused.
pub(super) fn server_name(name: &str) -> Result<&str> {
    Some(name.trim()).filter(|n| !n.is_empty()).ok_or_else(|| AppError::Invalid(tr!("A private server needs a name.")))
}

pub(super) fn settings_of(vip_server_id: i64, r: VipServerResponse) -> crate::model::PrivateServerSettings {
    let (sub, perms) = (r.subscription, r.permissions);
    let allowed_users = perms
        .as_ref()
        .and_then(|p| p.users.as_ref())
        .into_iter()
        .flatten()
        .filter_map(|u| {
            Some(crate::model::AllowedUser {
                user_id: u.id?,
                username: u.name.clone().unwrap_or_default(),
                display_name: u.display_name.clone().unwrap_or_default(),
            })
        })
        .collect();
    crate::model::PrivateServerSettings {
        vip_server_id,
        name: r.name.unwrap_or_default(),
        active: r.active.unwrap_or_default(),
        friends_allowed: perms.as_ref().and_then(|p| p.friends_allowed).unwrap_or_default(),
        allowed_users,
        renews: sub.as_ref().and_then(|s| s.active).unwrap_or_default(),
        expired: sub.as_ref().and_then(|s| s.expired).unwrap_or_default(),
        expires: sub.as_ref().and_then(|s| s.expiration_date.clone()),
        price: sub.and_then(|s| s.price),
    }
}

pub(super) fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|e| {
        // The category and place only: the message can quote the body.
        log::warn!("unreadable Roblox answer: {:?} error at line {} column {}", e.classify(), e.line(), e.column());
        unreadable()
    })
}

/// One top-level field of a JSON object answer; missing or mistyped is unreadable.
pub(super) fn field<T: DeserializeOwned>(mut v: Value, name: &str) -> Result<T> {
    serde_json::from_value(v.get_mut(name).map(Value::take).unwrap_or_default()).map_err(|e| {
        log::warn!("unreadable Roblox answer: field \"{name}\" is missing or {:?}", e.classify());
        unreadable()
    })
}

fn unreadable() -> AppError {
    AppError::Roblox("unreadable response".into())
}

/// Positive ids, each once (Roblox fails a whole presence batch on one id ≤ 0).
pub(super) fn valid_ids(ids: &[i64]) -> Vec<i64> {
    let mut ids: Vec<i64> = ids.iter().copied().filter(|&id| id > 0).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub(super) fn csv(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// `url` with `&cursor=` when there is one (URL-encoded, passed through opaque).
pub(super) fn with_cursor(mut url: String, cursor: Option<String>) -> String {
    if let Some(c) = cursor {
        url.push_str("&cursor=");
        url.push_str(&crate::launcher::uri::encode(&c));
    }
    url
}

/// A list read page by page: `page(cursor)` gives a page's rows and the next cursor (None or
/// empty: the end), `gap` apart, at most `max` pages. A first page that fails is the error; a
/// later one keeps what was read (`more`, not `complete`). Stopping at `max` is logged (`more`).
pub(super) async fn paged<T, F, Fut>(what: &str, max: usize, gap: Duration, mut page: F) -> Result<Listed<T>>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<T>, Option<String>)>>,
{
    let mut out = Listed { items: Vec::new(), more: false, complete: true };
    let mut cursor = None;
    for n in 0..max {
        if n > 0 && !gap.is_zero() {
            tokio::time::sleep(gap).await;
        }
        match page(cursor.take()).await {
            Ok((rows, next)) => {
                out.items.extend(rows);
                match next.filter(|c| !c.is_empty()) {
                    Some(c) => cursor = Some(c),
                    None => return Ok(out),
                }
            }
            Err(e) if n == 0 => return Err(e),
            Err(e) => {
                log::info!("{what}: page {} failed, keeping the {} read: {e}", n + 1, out.items.len());
                out.more = true;
                out.complete = false;
                return Ok(out);
            }
        }
    }
    log::info!("{what}: stopped at {max} pages");
    out.more = true;
    Ok(out)
}

/// Keeps Completed rows with a URL in `out` (by `targetId`); returns the ids still Pending.
pub(super) fn sort_thumbnails(page: Thumbnails, out: &mut HashMap<i64, String>) -> Vec<i64> {
    let mut pending = Vec::new();
    for t in page.data {
        match (t.state.as_str(), t.image_url) {
            // The UI loads these as images: Roblox's CDN only.
            ("Completed", Some(url)) if is_rbxcdn(&url) => {
                out.insert(t.target_id, url);
            }
            ("Pending", _) => pending.push(t.target_id),
            (state, _) => log::debug!("thumbnail for {} dropped ({:?})", t.target_id, state.chars().take(64).collect::<String>()),
        }
    }
    pending
}

/// The Charts' game lists (pure): only lists of games, without ads, games without ids or
/// empty lists; icons are filled in later.
pub(super) fn popular_of(page: types::ExploreSorts) -> Vec<crate::model::GameSort> {
    page.sorts
        .into_iter()
        .filter(|s| s.content_type == "Games" && !s.sort_id.is_empty())
        .map(|s| crate::model::GameSort {
            id: s.sort_id,
            name: s.sort_display_name,
            games: s
                .games
                .into_iter()
                .filter(|g| !g.is_sponsored)
                .filter_map(|g| {
                    Some(crate::model::PopularGame {
                        universe_id: g.universe_id.filter(|&id| id > 0)?,
                        root_place_id: g.root_place_id.filter(|&id| id > 0)?,
                        name: g.name,
                        playing: g.player_count,
                        up_votes: g.total_up_votes,
                        down_votes: g.total_down_votes,
                        icon_url: None,
                    })
                })
                .collect(),
        })
        .filter(|s| !s.games.is_empty())
        .collect()
}

/// The error `collectibles` gives for an inventory its owner hid (HTTP 403 without a challenge).
pub fn is_private_inventory(e: &AppError) -> bool {
    matches!(e, AppError::Roblox(m) if m == "HTTP 403")
}

/// An https URL on *.rbxcdn.com.
pub(super) fn is_rbxcdn(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| h.ends_with(".rbxcdn.com")))
}

/// Names of the enabled 2-step methods; recovery codes and the password don't count.
pub(super) fn enabled_methods(config: TwoStepConfig) -> Vec<String> {
    let name = |v: &Value| match v {
        Value::Number(n) => MEDIA_TYPES.get(usize::try_from(n.as_u64()?).ok()?).copied(),
        Value::String(s) => MEDIA_TYPES.iter().find(|m| m.eq_ignore_ascii_case(s)).copied(),
        _ => None,
    };
    config
        .methods
        .iter()
        .filter(|m| m.enabled)
        .filter_map(|m| {
            let n = name(&m.media_type);
            if n.is_none() {
                log::debug!("2-step: unknown mediaType {:?}", m.media_type.to_string().chars().take(64).collect::<String>());
            }
            n
        })
        .filter(|n| !matches!(*n, "RecoveryCode" | "Password"))
        .map(String::from)
        .collect()
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
