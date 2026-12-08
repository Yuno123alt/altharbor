//! Game, server and thumbnail calls.

use super::*;

impl Client {
    /// `GET games.roblox.com/v2/games/{placeId}/servers/Public?orderBy=..&excludeFullGames=..&limit=..&cursor=..`
    /// (`endpoints::SERVERS_PUBLIC`; the website's own list). `limit` must be 10, 25, 50 or 100
    /// (anything else → `Invalid` without a call). `cookie` optional; Recommended / BestLatency
    /// without one get Roblox's 400 code 7 → `Invalid("Pick an account to sort by ...")`.
    /// Parsing is lenient (only id / maxPlayers / playing required, unknown fields ignored,
    /// rows with a missing id dropped); the cursor is URL-encoded and passed through opaque.
    #[allow(clippy::too_many_arguments)] // one per query parameter, as the IPC command has them
    pub async fn servers_public(
        &self,
        account_id: i64,
        cookie: Option<&Secret>,
        place_id: i64,
        order: crate::model::ServerOrder,
        exclude_full: bool,
        limit: u8,
        cursor: Option<&str>,
    ) -> Result<crate::model::ServerPage> {
        use crate::model::{GameServer, ServerOrder, ServerPage};
        if ![10, 25, 50, 100].contains(&limit) {
            return Err(AppError::Invalid(tr!("A server page holds 10, 25, 50 or 100 servers.")));
        }
        let order_by = match order {
            ServerOrder::OccupancyDesc => "OccupancyDesc",
            ServerOrder::OccupancyAsc => "OccupancyAsc",
            ServerOrder::Recommended => "Recommended",
            ServerOrder::BestLatency => "BestLatency",
        };
        let route = endpoints::SERVERS_PUBLIC;
        let mut url = format!(
            "{}?orderBy={order_by}&excludeFullGames={exclude_full}&limit={limit}",
            endpoints::fill(route, place_id)
        );
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            url.push_str("&cursor=");
            url.push_str(&crate::launcher::uri::encode(c));
        }
        let list: ServerList = self.get(route, &url, account_id, cookie).await?;
        if list.data.is_none() {
            log::debug!("servers_public: place {place_id} answer has no data");
        }
        let rows = list.data.unwrap_or_default();
        let total = rows.len();
        let servers: Vec<GameServer> = rows.into_iter().filter_map(|r| {
            Some(GameServer {
                // A job id goes into a launch URI: GUIDs only.
                id: r.id.filter(|id| crate::launcher::target::is_uuid(id))?,
                playing: r.playing?,
                max_players: r.max_players?,
                fps: r.fps,
                ping: r.ping,
                friend_count: r.friend_count,
            })
        }).collect();
        if servers.len() < total {
            log::debug!("servers_public: place {place_id}: {} of {total} row(s) dropped", total - servers.len());
        }
        Ok(ServerPage { servers, next_cursor: list.next_page_cursor.filter(|c| !c.is_empty()) })
    }

    /// `GET apis.roblox.com/universes/v1/places/{placeId}/universe` (no cookie): the place's
    /// universe; `{"universeId": null}` (unknown place) → None, as is an id ≤ 0 (no call).
    pub async fn place_universe(&self, place_id: i64) -> Result<Option<i64>> {
        if place_id <= 0 {
            return Ok(None);
        }
        let route = endpoints::PLACE_UNIVERSE;
        field(self.get(route, &endpoints::fill(route, place_id), 0, None).await?, "universeId")
    }

    /// `GET games.roblox.com/v1/games?universeIds=` (no cookie, ≤50 per call, the existing
    /// `GAMES` endpoint) with everything `GameInfo` needs: id, rootPlaceId, name, creator.name,
    /// playing, visits, maxPlayers, createVipServersAllowed. Lenient: missing or null fields
    /// default; unknown universes, and rows without id or rootPlaceId, are absent.
    pub async fn games(&self, universe_ids: &[i64]) -> Result<Vec<GameDetails>> {
        let mut out = Vec::new();
        for chunk in valid_ids(universe_ids).chunks(50) {
            let url = endpoints::fill(endpoints::GAMES, csv(chunk));
            let page: Data<Game> = self.get(endpoints::GAMES, &url, 0, None).await?;
            let (rows, before) = (page.data.len(), out.len());
            out.extend(page.data.into_iter().filter_map(|g| {
                let group_id = g.creator.as_ref().filter(|c| c.kind.as_deref() == Some("Group")).and_then(|c| c.id);
                Some(GameDetails {
                    universe_id: g.id?,
                    root_place_id: g.root_place_id?,
                    name: g.name.unwrap_or_default(),
                    creator: g.creator.and_then(|c| c.name).unwrap_or_default(),
                    group_id,
                    avatar_type: g.universe_avatar_type.and_then(|v| v.as_str().map(str::to_owned)).filter(|s| !s.is_empty()),
                    copying: g.copying_allowed,
                    playing: g.playing.unwrap_or_default(),
                    visits: g.visits.unwrap_or_default(),
                    max_players: g.max_players.unwrap_or_default(),
                    private_servers: g.create_vip_servers_allowed.unwrap_or_default(),
                    favourites: g.favorited_count.unwrap_or_default(),
                    created: g.created,
                    updated: g.updated,
                    genre: g.genre_l1.or(g.genre).filter(|s| !s.is_empty() && s != "All"),
                    subgenre: g.genre_l2.filter(|s| !s.is_empty()),
                })
            }));
            if out.len() - before < rows {
                log::debug!("games: {} of {rows} row(s) without id or rootPlaceId", rows - (out.len() - before));
            }
        }
        Ok(out)
    }

    /// `GET apis.roblox.com/explore-api/v1/get-sorts` (no cookie; `session_id`, a uuid, groups the
    /// calls of one run as the website's do): the Charts' game lists (`popular_of`).
    pub async fn popular_games(&self, session_id: &str) -> Result<Vec<crate::model::GameSort>> {
        let url = endpoints::fill(endpoints::EXPLORE_SORTS, session_id);
        Ok(popular_of(self.get(endpoints::EXPLORE_SORTS, &url, 0, None).await?))
    }

    /// `GET thumbnails.roblox.com/v1/games/icons?universeIds=..` (no cookie, `GAME_ICONS`): universe
    /// id → image URL (`thumbnails`).
    pub async fn game_icons(&self, universe_ids: &[i64]) -> (HashMap<i64, String>, bool) {
        self.thumbnails(endpoints::GAME_ICONS, universe_ids).await
    }

    /// Icons from a thumbnails `route` whose `{}` takes ≤100 ids (no cookie): id → image URL for
    /// `Completed` icons, and whether every icon came back: a call that fails (logged), or an icon
    /// Roblox is still making, leaves it out, and the answer isn't complete (callers don't keep it).
    async fn thumbnails(&self, route: &'static str, ids: &[i64]) -> (HashMap<i64, String>, bool) {
        let mut out = HashMap::new();
        let mut complete = true;
        for chunk in valid_ids(ids).chunks(100) {
            let url = endpoints::fill(route, csv(chunk));
            match self.get(route, &url, 0, None).await {
                Ok(page) => {
                    complete &= sort_thumbnails(page, &mut out).is_empty();
                }
                Err(e) => {
                    log::debug!("icons: a call of {} failed: {e}", chunk.len());
                    complete = false;
                }
            }
        }
        (out, complete)
    }

    /// `GET games.roblox.com/v1/games/votes?universeIds=` (no cookie): (up, down); None when
    /// Roblox doesn't list the universe.
    pub async fn game_votes(&self, universe_id: i64) -> Result<Option<(i64, i64)>> {
        let route = endpoints::GAME_VOTES;
        let rows: Data<VoteRow> = self.get(route, &endpoints::fill(route, universe_id), 0, None).await?;
        Ok(rows.data.into_iter().find(|r| r.id == Some(universe_id)).map(|r| (r.up_votes.unwrap_or(0), r.down_votes.unwrap_or(0))))
    }

    /// A game's passes (`GAME_PASSES`, no cookie; ≤5 pages of 100) with their icons. A pass off
    /// sale has no price; rows without an id are dropped.
    pub async fn game_passes(&self, universe_id: i64) -> Result<Listed<crate::model::GamePass>> {
        let route = endpoints::GAME_PASSES;
        let mut list = paged("game passes", MAX_LIST_PAGES, Duration::ZERO, |token| {
            let mut url = endpoints::fill(route, universe_id);
            if let Some(t) = token {
                url.push_str("&pageToken=");
                url.push_str(&crate::launcher::uri::encode(&t));
            }
            async move {
                let page: PassPage = self.get(route, &url, 0, None).await?;
                let rows = page.game_passes.unwrap_or_default().into_iter().filter_map(|p| {
                    Some(crate::model::GamePass {
                        id: p.id?,
                        name: p.display_name.or(p.name).unwrap_or_default(),
                        price: p.price.filter(|_| p.is_for_sale == Some(true)),
                        icon_url: None,
                    })
                });
                Ok((rows.collect(), page.next_page_token))
            }
        })
        .await?;
        let (icons, complete) = self.thumbnails(endpoints::PASS_ICONS, &list.items.iter().map(|p| p.id).collect::<Vec<_>>()).await;
        for p in &mut list.items {
            p.icon_url = icons.get(&p.id).cloned();
        }
        list.complete &= complete;
        Ok(list)
    }

    /// A game's badges (`GAME_BADGES`, no cookie; ≤5 pages of 100), in Roblox's order, with their
    /// icons. Disabled badges are left out.
    pub async fn game_badges(&self, universe_id: i64) -> Result<Listed<crate::model::GameBadge>> {
        let route = endpoints::GAME_BADGES;
        let mut list = paged("badges", MAX_LIST_PAGES, Duration::ZERO, |cursor| {
            let url = with_cursor(endpoints::fill(route, universe_id), cursor);
            async move {
                let page: BadgePage = self.get(route, &url, 0, None).await?;
                let rows = page.data.unwrap_or_default().into_iter().filter(|b| b.enabled != Some(false)).filter_map(|b| {
                    let stats = b.statistics.unwrap_or_default();
                    Some(crate::model::GameBadge {
                        id: b.id?,
                        name: b.display_name.or(b.name).unwrap_or_default(),
                        awarded: stats.awarded_count.unwrap_or(0),
                        awarded_yesterday: stats.past_day_awarded_count.unwrap_or(0),
                        win_rate: stats.win_rate_percentage.filter(|r| r.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0),
                        icon_url: None,
                    })
                });
                Ok((rows.collect(), page.next_page_cursor))
            }
        })
        .await?;
        let (icons, complete) = self.thumbnails(endpoints::BADGE_ICONS, &list.items.iter().map(|b| b.id).collect::<Vec<_>>()).await;
        for b in &mut list.items {
            b.icon_url = icons.get(&b.id).cloned();
        }
        list.complete &= complete;
        Ok(list)
    }

    /// A game's age rating (`AGE_RATING`, POST, no cookie): its label and the content it was rated
    /// for. None when Roblox gives no rating.
    pub async fn age_rating(&self, universe_id: i64) -> Result<Option<crate::model::AgeRating>> {
        let url = endpoints::AGE_RATING;
        let body = serde_json::json!({ "universeId": universe_id.to_string() });
        let (_, bytes, _) = self.request(Method::POST, url, url, Some(&body), 0, None).await?;
        let details = json::<AgeRecommendation>(&bytes)?.age_recommendation_details.unwrap_or_default();
        let Some(label) = details.summary.and_then(|s| s.age_recommendation) else { return Ok(None) };
        let Some(name) = label.display_name.filter(|n| !n.is_empty()) else { return Ok(None) };
        let descriptors = details
            .descriptor_usages
            .into_iter()
            .filter(|u| u.contains != Some(false))
            .filter_map(|u| u.descriptor?.display_name.filter(|n| !n.is_empty()))
            .collect();
        Ok(Some(crate::model::AgeRating { label: name, minimum_age: label.minimum_age, descriptors }))
    }

    /// Whether the game is archived (`UNIVERSE`, no cookie).
    pub async fn universe_archived(&self, universe_id: i64) -> Result<Option<bool>> {
        let route = endpoints::UNIVERSE;
        Ok(self.get::<UniverseRow>(route, &endpoints::fill(route, universe_id), 0, None).await?.is_archived)
    }

    /// How many places a game has (`UNIVERSE_PLACES`, no cookie; ≤2 pages of 100).
    pub async fn universe_places(&self, universe_id: i64) -> Result<Listed<i64>> {
        let route = endpoints::UNIVERSE_PLACES;
        paged("places", 2, Duration::ZERO, |cursor| {
            let url = with_cursor(endpoints::fill(route, universe_id), cursor);
            async move {
                let page: IdPage = self.get(route, &url, 0, None).await?;
                Ok((page.data.unwrap_or_default().into_iter().filter_map(|r| r.id).collect(), page.next_page_cursor))
            }
        })
        .await
    }
}
