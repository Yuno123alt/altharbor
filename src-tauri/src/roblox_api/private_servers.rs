//! Private (VIP) server calls.

use super::*;

impl Client {
    /// `GET games.roblox.com/v1/games/{placeId}/private-servers?cursor=..` with the account's
    /// cookie (Roblox only answers signed in). Lenient parsing: `data[]` rows with `vipServerId`,
    /// `name`, `owner{id,name}`, `playing`, `maxPlayers`, `id` (job id, may be absent),
    /// `accessCode` (only present when this account can join), `nextPageCursor`,
    /// `gameJoinRestricted`. Job ids and access codes that aren't GUIDs are dropped.
    pub async fn private_servers(
        &self,
        account_id: i64,
        cookie: &Secret,
        place_id: i64,
        cursor: Option<&str>,
    ) -> Result<crate::model::PrivateServerPage> {
        use crate::launcher::target::is_uuid;
        use crate::model::{PrivateServer, PrivateServerPage};
        let route = endpoints::SERVERS_PRIVATE;
        // The query the website sends.
        let mut url = endpoints::fill(route, place_id) + "?sortOrder=Desc&excludeFullGames=false";
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            url.push_str("&cursor=");
            url.push_str(&crate::launcher::uri::encode(c));
        }
        let list: PrivateServerList = self.get(route, &url, account_id, Some(cookie)).await?;
        let rows = list.data.unwrap_or_default();
        let total = rows.len();
        let (mut bad_job, mut bad_code) = (0usize, 0usize);
        let servers: Vec<PrivateServer> = rows.into_iter().filter_map(|r| {
            let (owner_id, owner_name) = r.owner.map_or((None, None), |o| (o.id, o.name));
            bad_job += usize::from(r.id.as_deref().is_some_and(|id| !is_uuid(id)));
            bad_code += usize::from(r.access_code.as_deref().is_some_and(|c| !is_uuid(c)));
            Some(PrivateServer {
                vip_server_id: r.vip_server_id?,
                name: r.name.unwrap_or_default(),
                owner_id,
                owner_name,
                playing: r.playing.unwrap_or_default(),
                max_players: r.max_players.unwrap_or_default(),
                job_id: r.id.filter(|id| is_uuid(id)),
                access_code: r.access_code.filter(|code| is_uuid(code)),
            })
        }).collect();
        if servers.len() < total || bad_job + bad_code > 0 {
            log::debug!(
                "private_servers: place {place_id}: {} of {total} row(s) without vipServerId, {bad_job} job id(s) and {bad_code} access code(s) not GUIDs",
                total - servers.len()
            );
        }
        Ok(PrivateServerPage {
            servers,
            next_cursor: list.next_page_cursor.filter(|c| !c.is_empty()),
            join_restricted: list.game_join_restricted.unwrap_or_default(),
        })
    }

    /// `GET games.roblox.com/v1/vip-servers/{id}` as its owner (403 for anyone else). Lenient;
    /// the answer's join secrets are never read.
    pub async fn vip_server(&self, account_id: i64, cookie: &Secret, vip_server_id: i64) -> Result<crate::model::PrivateServerSettings> {
        let route = endpoints::VIP_SERVER;
        let r: VipServerResponse = self.get(route, &endpoints::fill(route, vip_server_id), account_id, Some(cookie)).await?;
        Ok(settings_of(vip_server_id, r))
    }

    /// `PATCH /v1/vip-servers/{id} {name, active, newJoinCode}` and
    /// `PATCH …/permissions {friendsAllowed, usersToAdd, usersToRemove}` with only the parts
    /// `patch` sets; neither is sent when it has none, so an empty patch makes no call. A name
    /// that trims to nothing is refused first. Callers re-read with `vip_server`.
    pub async fn vip_server_update(
        &self,
        account_id: i64,
        cookie: &Secret,
        vip_server_id: i64,
        patch: &crate::model::PrivateServerPatch,
    ) -> Result<()> {
        let mut server = serde_json::Map::new();
        if let Some(name) = &patch.name {
            server.insert("name".into(), server_name(name)?.into());
        }
        if let Some(active) = patch.active {
            server.insert("active".into(), active.into());
        }
        if patch.new_join_code == Some(true) {
            server.insert("newJoinCode".into(), true.into());
        }
        let mut permissions = serde_json::Map::new();
        if let Some(friends) = patch.friends_allowed {
            permissions.insert("friendsAllowed".into(), friends.into());
        }
        for (key, ids) in [("usersToAdd", &patch.users_to_add), ("usersToRemove", &patch.users_to_remove)] {
            let ids = valid_ids(ids.as_deref().unwrap_or_default());
            if !ids.is_empty() {
                permissions.insert(key.into(), ids.into());
            }
        }
        for (route, body) in [(endpoints::VIP_SERVER, server), (endpoints::VIP_SERVER_PERMISSIONS, permissions)] {
            if !body.is_empty() {
                let url = endpoints::fill(route, vip_server_id);
                self.request(Method::PATCH, route, &url, Some(&Value::Object(body)), account_id, Some(cookie)).await?;
            }
        }
        Ok(())
    }

    /// `PATCH /v1/vip-servers/{id}/subscription {active, price}`: auto-renew on (spends `price`
    /// Robux a month) or off. `price` is what the owner was shown.
    pub async fn vip_server_subscription(&self, account_id: i64, cookie: &Secret, vip_server_id: i64, active: bool, price: i64) -> Result<()> {
        let route = endpoints::VIP_SERVER_SUBSCRIPTION;
        let body = serde_json::json!({ "active": active, "price": price });
        self.request(Method::PATCH, route, &endpoints::fill(route, vip_server_id), Some(&body), account_id, Some(cookie)).await.map(|_| ())
    }

    /// `POST /v1/games/vip-servers/{universeId} {name, expectedPrice, isPurchaseConfirmed:true,
    /// idempotencyKey}`: buys a private server (spends Robux). Roblox refuses, charging nothing,
    /// when `expected_price` isn't the real price. A blank name or a key that isn't a UUID is
    /// refused first. The answer (it holds the join secrets) isn't read: a 2xx is the purchase.
    pub async fn vip_server_buy(
        &self,
        account_id: i64,
        cookie: &Secret,
        universe_id: i64,
        name: &str,
        expected_price: i64,
        idempotency_key: &str,
    ) -> Result<()> {
        let name = server_name(name)?;
        if !crate::launcher::target::is_uuid(idempotency_key) {
            return Err(AppError::Internal("bad idempotency key".into()));
        }
        let route = endpoints::VIP_SERVER_CREATE;
        let body = serde_json::json!({
            "name": name,
            "expectedPrice": expected_price,
            "isPurchaseConfirmed": true,
            "idempotencyKey": idempotency_key,
        });
        self.request(Method::POST, route, &endpoints::fill(route, universe_id), Some(&body), account_id, Some(cookie)).await.map(|_| ())
    }
}
