//! Images, votes, passes, collectibles and bans.

use super::*;

#[test]
fn images_only_from_roblox_cdn() {
    assert!(super::super::is_rbxcdn("https://tr.rbxcdn.com/180DAY-abc/150/150/Image/Png/noFilter"));
    for url in ["http://tr.rbxcdn.com/x", "https://rbxcdn.com.evil.example/x", "https://evil.example/tr.rbxcdn.com", "", "javascript:alert(1)"] {
        assert!(!super::super::is_rbxcdn(url), "{url}");
    }
}

#[test]
fn client_version_answer() {
    for name in ["multiinstance-client-version-windowsplayer.json", "multiinstance-client-version-windowsplayer-channel-live.json"] {
        assert_eq!(client_version_of(fixture(name).as_bytes()).unwrap(), "version-9ac8595712b447a7", "{name}");
    }
    for bad in [
        r#"{"clientVersionUpload":"version-9AC8595712B447A7"}"#,
        r#"{"clientVersionUpload":"version-9ac8595712b447a"}"#,
        r#"{"clientVersionUpload":"../../evil"}"#,
        r#"{"clientVersionUpload":""}"#,
        r#"{"version":"0.744.0.7441080"}"#,
        "not json",
    ] {
        assert!(client_version_of(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn a_huge_rate_limit_window_neither_panics_nor_stalls() {
    let c = Client::new(Arc::new(|_, _| {}));
    c.set_window("r", 0, u64::MAX);
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    assert!(matches!(rt.block_on(c.wait_turn("r")), Err(AppError::RateLimited(_))));
}

#[test]
fn popular_keeps_game_lists_without_ads() {
    // Trimmed from a live get-sorts answer (2026-11-08): a filters row, two game lists.
    let page: types::ExploreSorts = serde_json::from_str(
        r#"{"sorts":[
            {"contentType":"Filters","sortId":"filters_v5","sortDisplayName":"","filters":[]},
            {"contentType":"Games","sortId":"top-trending","sortDisplayName":"Top Trending","games":[
                {"universeId":994732206,"rootPlaceId":2753915549,"name":"Blox Fruits","playerCount":338925,"totalUpVotes":10,"totalDownVotes":2,"isSponsored":false},
                {"universeId":5,"rootPlaceId":6,"name":"An ad","playerCount":1,"isSponsored":true},
                {"universeId":null,"rootPlaceId":7,"name":"No id"}
            ]},
            {"contentType":"Games","sortId":"empty","sortDisplayName":"Only ads","games":[{"universeId":8,"rootPlaceId":9,"isSponsored":true}]}
        ],"nextSortsPageToken":"x"}"#,
    )
    .unwrap();
    let sorts = popular_of(page);
    assert_eq!(sorts.len(), 1, "filters and lists left empty go");
    assert_eq!((sorts[0].id.as_str(), sorts[0].name.as_str()), ("top-trending", "Top Trending"));
    assert_eq!(sorts[0].games.len(), 1, "no ads, no rows without ids");
    let g = &sorts[0].games[0];
    assert_eq!((g.universe_id, g.root_place_id, g.playing, g.up_votes, g.down_votes), (994732206, 2753915549, 338925, 10, 2));
    assert_eq!(g.icon_url, None);
}

#[tokio::test]
async fn game_votes_match_by_universe() {
    let votes = r#"{"data":[{"id":9,"upVotes":1,"downVotes":2},{"id":383310974,"upVotes":9623620,"downVotes":1516142}]}"#;
    let (base, reqs) = serve(vec![ok(votes), ok(r#"{"data":[]}"#)]);
    let (c, _) = client(&base);
    assert_eq!(c.game_votes(383310974).await.unwrap(), Some((9623620, 1516142)));
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /v1/games/votes?universeIds=383310974 HTTP/1.1");
    assert!(!has(&req, "\r\ncookie:"));
    assert_eq!(c.game_votes(383310974).await.unwrap(), None, "a universe Roblox doesn't list");
}

#[tokio::test]
async fn game_passes_page_by_token_with_icons() {
    let first = r#"{"gamePasses":[{"id":1,"name":"vip","displayName":"VIP","isForSale":true,"price":480},
        {"id":2,"name":"Old","isForSale":false,"price":null},{"id":4,"name":"Priced off sale","isForSale":false,"price":50},
        {"name":"no id","price":5}],"nextPageToken":"id_2z/+="}"#;
    let second = r#"{"gamePasses":[{"id":3,"displayName":"Griffin","isForSale":true,"price":99}],"nextPageToken":""}"#;
    let icons = r#"{"data":[{"targetId":3,"state":"Completed","imageUrl":"https://tr.rbxcdn.com/3"},
        {"targetId":1,"state":"Completed","imageUrl":"https://tr.rbxcdn.com/1"}]}"#;
    let (base, reqs) = serve(vec![ok(first), ok(second), ok(icons)]);
    let (c, _) = client(&base);
    let list = c.game_passes(383310974).await.unwrap();
    let pass = |id, name: &str, price, icon: Option<&str>| crate::model::GamePass { id, name: name.into(), price, icon_url: icon.map(Into::into) };
    assert_eq!(
        list.items,
        [pass(1, "VIP", Some(480), Some("https://tr.rbxcdn.com/1")), pass(2, "Old", None, None), pass(4, "Priced off sale", None, None), pass(3, "Griffin", Some(99), Some("https://tr.rbxcdn.com/3"))]
    );
    assert!(!list.more && list.complete);
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /game-passes/v1/universes/383310974/game-passes?passView=Full&pageSize=100 HTTP/1.1");
    assert!(has(&req, "\r\norigin: https://www.roblox.com") && !has(&req, "\r\ncookie:"));
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /game-passes/v1/universes/383310974/game-passes?passView=Full&pageSize=100&pageToken=id_2z%2F%2B%3D HTTP/1.1");
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v1/game-passes?gamePassIds=1,2,3,4&size=150x150&format=Png HTTP/1.1");
}

#[tokio::test]
async fn badges_stop_at_the_cap_and_keep_win_rate_as_fraction() {
    let page = |n: u32| {
        ok(&format!(
            r#"{{"nextPageCursor":"c{n}","data":[{{"id":{n},"name":"b{n}","displayName":"Badge {n}","enabled":true,
                "statistics":{{"pastDayAwardedCount":3,"awardedCount":1563733,"winRatePercentage":0.0015}}}},
                {{"id":{},"name":"off","enabled":false}},{{"id":{},"name":"bare"}}]}}"#,
            n + 100,
            n + 200
        ))
    };
    let mut responses: Vec<String> = (1..=5).map(page).collect();
    responses.push(ok(r#"{"data":[]}"#));
    let (base, reqs) = serve(responses);
    let (c, _) = client(&base);
    let list = c.game_badges(1).await.unwrap();
    assert!(list.more && list.complete, "stopped at the cap: more, but nothing failed");
    assert_eq!(list.items.len(), 10, "5 pages of an enabled badge and a bare one; disabled ones left out");
    let b = &list.items[0];
    assert_eq!((b.id, b.name.as_str(), b.awarded, b.awarded_yesterday, b.win_rate), (1, "Badge 1", 1563733, 3, 0.0015));
    let bare = &list.items[1];
    assert_eq!((bare.name.as_str(), bare.awarded, bare.win_rate), ("bare", 0, 0.0));
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v1/universes/1/badges?limit=100&sortOrder=Asc HTTP/1.1");
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v1/universes/1/badges?limit=100&sortOrder=Asc&cursor=c1 HTTP/1.1");
}

#[tokio::test]
async fn a_later_page_failing_keeps_what_was_read() {
    let first = r#"{"nextPageCursor":"next","data":[{"assetId":1029025,"name":"Fedora","recentAveragePrice":431023}]}"#;
    let (base, _reqs) = serve(vec![ok(first), reply("500 Internal Server Error", &[], "{}"), reply("500 Internal Server Error", &[], "{}")]);
    let (c, _) = client(&base);
    let cookie = Secret::new("C");
    let list = c.collectibles(3, &cookie, 156).await.unwrap();
    assert_eq!(list.items.len(), 1);
    assert!(list.more && !list.complete, "cut short: not complete");
    assert!(c.collectibles(3, &cookie, 156).await.is_err(), "the first page failing is the error");
}

#[tokio::test]
async fn collectibles_send_the_cookie_and_add_up_copies() {
    let first = r#"{"nextPageCursor":"21748508_1_79","data":[
        {"userAssetId":1,"assetId":1029025,"name":"The Classic ROBLOX Fedora","recentAveragePrice":431023},
        {"userAssetId":2,"assetId":1365767,"name":"Valkyrie Helm","recentAveragePrice":null},
        {"userAssetId":3,"name":"no asset id","recentAveragePrice":5}]}"#;
    let second = r#"{"nextPageCursor":null,"data":[{"userAssetId":4,"assetId":1029025,"name":"The Classic ROBLOX Fedora","recentAveragePrice":431023}]}"#;
    let (base, reqs) = serve(vec![ok(first), ok(second)]);
    let (c, _) = client(&base);
    let list = c.collectibles(3, &Secret::new("C"), 156).await.unwrap();
    assert!(!list.more && list.complete);
    assert_eq!(
        list.items,
        [
            Holding { asset_id: 1029025, name: "The Classic ROBLOX Fedora".into(), copies: 2, rap: 431023 },
            Holding { asset_id: 1365767, name: "Valkyrie Helm".into(), copies: 1, rap: 0 },
        ]
    );
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /v1/users/156/assets/collectibles?limit=100&sortOrder=Asc HTTP/1.1");
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=C"));
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v1/users/156/assets/collectibles?limit=100&sortOrder=Asc&cursor=21748508_1_79 HTTP/1.1");
}

#[tokio::test]
async fn a_hidden_inventory_is_told_apart() {
    let hidden = r#"{"errors":[{"code":11,"message":"You don't have permissions to view the specified user's inventory."}]}"#;
    let (base, _reqs) = serve(vec![reply("403 Forbidden", &[], hidden), reply("500 Internal Server Error", &[], "{}"), reply("500 Internal Server Error", &[], "{}")]);
    let (c, _) = client(&base);
    let e = c.collectibles(3, &Secret::new("C"), 2).await.unwrap_err();
    assert!(super::super::is_private_inventory(&e), "{e:?}");
    let e = c.collectibles(3, &Secret::new("C"), 2).await.unwrap_err();
    assert!(!super::super::is_private_inventory(&e), "a failure is not a hidden inventory: {e:?}");
}

#[tokio::test]
async fn age_rating_posts_the_universe_and_keeps_what_it_contains() {
    let body = r#"{"ageRecommendationDetails":{"summary":{"ageRecommendation":{"displayName":"Mild","minimumAge":9}},
        "descriptorUsages":[{"descriptor":{"displayName":"Violence (Repeated/Mild)"},"contains":true},
        {"descriptor":{"displayName":"Blood"},"contains":false},{"descriptor":null}]}}"#;
    let (base, reqs) = serve(vec![ok(body), ok("{}")]);
    let (c, _) = client(&base);
    let r = c.age_rating(994732206).await.unwrap().unwrap();
    assert_eq!((r.label.as_str(), r.minimum_age, r.descriptors), ("Mild", Some(9), vec!["Violence (Repeated/Mild)".to_string()]));
    let req = reqs.recv().unwrap();
    assert!(first_line(&req).starts_with("POST /experience-guidelines-api/experience-guidelines/get-age-recommendation"));
    assert!(has(&req, "\r\norigin: https://www.roblox.com") && req.contains(r#"{"universeId":"994732206"}"#));
    assert_eq!(c.age_rating(1).await.unwrap(), None, "no rating: none");
}

#[tokio::test]
async fn a_players_groups_badges_and_games_read_leniently() {
    let groups = r#"{"data":[{"group":{"id":9,"name":"Small","memberCount":10,"hasVerifiedBadge":false},"role":{"id":1,"name":"Member","rank":1}},
        {"group":{"id":8,"name":"Big","memberCount":1000,"hasVerifiedBadge":true},"role":{"id":2,"name":"Owner","rank":255}},{"group":null}]}"#;
    let badges = r#"[{"id":1,"name":"Veteran","description":"old","imageUrl":"https://images.rbxcdn.com/v.png"},{"id":2,"name":"Odd","imageUrl":"https://evil.example/x.png"},{"name":"no id"}]"#;
    let games = r#"{"nextPageCursor":null,"data":[{"id":5,"name":"Obby","rootPlace":{"id":50},"placeVisits":24854},{"id":6,"name":"no place"}]}"#;
    let (base, reqs) = serve(vec![ok(groups), ok(badges), ok(games)]);
    let (c, _) = client(&base);
    let g = c.user_groups(156).await.unwrap();
    assert_eq!(g.iter().map(|g| (g.name.as_str(), g.role.as_str(), g.members)).collect::<Vec<_>>(), [("Big", "Owner", 1000), ("Small", "Member", 10)]);
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v2/users/156/groups/roles HTTP/1.1");
    let b = c.roblox_badges(156).await.unwrap();
    assert_eq!(b.iter().map(|b| (b.id, b.image_url.is_some())).collect::<Vec<_>>(), [(1, true), (2, false)], "icons only from Roblox's CDN");
    let list = c.user_games(156).await.unwrap();
    assert!(list.complete && !list.more);
    assert_eq!(list.items, [crate::model::PlayerGame { universe_id: 5, place_id: 50, name: "Obby".into(), visits: 24854 }]);
}
#[tokio::test]
async fn an_icon_still_being_made_leaves_the_answer_incomplete() {
    let pending = r#"{"data":[{"targetId":1,"state":"Completed","imageUrl":"https://tr.rbxcdn.com/1"},{"targetId":2,"state":"Pending","imageUrl":""}]}"#;
    let (base, _reqs) = serve(vec![ok(pending), ok(r#"{"data":[{"targetId":1,"state":"Completed","imageUrl":"https://tr.rbxcdn.com/1"}]}"#)]);
    let (c, _) = client(&base);
    let (icons, complete) = c.game_icons(&[1, 2]).await;
    assert_eq!((icons.len(), complete), (1, false), "asked again next time, not kept");
    assert_eq!(c.game_icons(&[1]).await, (HashMap::from([(1, "https://tr.rbxcdn.com/1".to_string())]), true));
}
// The moderation answer's shape is from Roblox's website, not a recording of a banned account
// (none was available): these fixtures are invented, and the parser trusts only these fields.
#[test]
fn ban_is_read_from_a_moderation_answer() {
    let banned = br#"{"punishedUserId":1,"punishmentTypeDescription":"Ban 7 Days","messageToUser":"Harassment","beginDate":"2026-12-01T10:00:00Z","endDate":"2026-12-08T10:00:00Z"}"#;
    let ban = types::Ban::from_body(banned).unwrap();
    assert_eq!(ban.reason, "Harassment");
    assert_eq!(ban.ends_at, Some(1_796_724_000_000));

    let permanent = br#"{"punishmentTypeDescription":"Account Deleted","messageToUser":"Scamming","endDate":null}"#;
    let ban = types::Ban::from_body(permanent).unwrap();
    assert_eq!((ban.reason.as_str(), ban.ends_at), ("Scamming", None));

    // No punishment: an empty object or null.
    assert!(types::Ban::from_body(b"{}").is_none());
    assert!(types::Ban::from_body(b"null").is_none());
    assert!(types::Ban::from_body(b"not json").is_none());
}

#[test]
fn iso_dates_survive_offsets_and_odd_input() {
    assert_eq!(types::iso_ms("2026-12-08T10:00:00-05:00"), Some(1_796_742_000_000), "an offset is applied");
    assert_eq!(types::iso_ms("2026-12-08T10:00:00+02:00"), Some(1_796_716_800_000));
    assert_eq!(types::iso_ms("2026-12-08T10:00:00.éé"), None, "no panic on non-digits");
    assert_eq!(types::iso_ms("2026-13-40T10:00:00Z"), None, "month and day in range");
    assert_eq!(types::iso_ms("2026-12-08"), None);
}

#[test]
fn iso_dates_become_unix_ms() {
    assert_eq!(types::iso_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(types::iso_ms("2026-12-08T10:00:00.123Z"), Some(1_796_724_000_123));
    assert_eq!(types::iso_ms("2024-02-29T00:00:00+00:00"), Some(1_709_164_800_000));
    assert_eq!(types::iso_ms("yesterday"), None);
}

#[tokio::test]
async fn moderation_check_reads_a_ban_and_a_clean_account() {
    let body = r#"{"punishmentTypeDescription":"Ban 1 Day","messageToUser":"Spam","endDate":"2026-12-08T10:00:00Z"}"#;
    let (base, reqs) = serve(vec![reply("200 OK", &[], body), reply("200 OK", &[], "{}")]);
    let (c, _) = client(&base);
    let ban = c.ban(5, &Secret::new("OLD")).await.unwrap().unwrap();
    assert_eq!((ban.reason.as_str(), ban.ends_at), ("Spam", Some(1_796_724_000_000)));
    let req = reqs.recv().unwrap();
    assert!(req.starts_with("GET /v1/not-approved HTTP/1.1\r\n"), "{req}");
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=OLD\r\n"));
    assert!(c.ban(5, &Secret::new("OLD")).await.unwrap().is_none(), "no punishment in the answer");
}
