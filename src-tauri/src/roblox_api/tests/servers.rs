//! Public games, servers, VIP servers and friends.

use super::*;

const SERVERS: &str = "GET /v2/games/920587237/servers/Public";

#[tokio::test]
async fn servers_public_sends_the_website_query_and_the_cookie() {
    let (base, reqs) = serve(vec![ok(&fixture("servers-v2-public-limit25.json"))]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");
    let cursor = "GioKKAgj+/x==";
    let page = c.servers_public(3, Some(&cookie), 920587237, ServerOrder::OccupancyDesc, true, 25, Some(cursor)).await.unwrap();
    assert_eq!(page.servers.len(), 25);
    assert_eq!(page.next_cursor.as_deref(), Some("GioKKAgjEiQ4YzBlNzgyYi05ZjlhLTQ0MjItOGZmMC03MTcwNjEzOTg1YWJwAQ=="));

    let req = reqs.recv().unwrap();
    let want = format!("{SERVERS}?orderBy=OccupancyDesc&excludeFullGames=true&limit=25&cursor=GioKKAgj%2B%2Fx%3D%3D HTTP/1.1");
    assert_eq!(first_line(&req), want);
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=OLD\r\n"));
}

#[tokio::test]
async fn servers_public_maps_each_order_and_sends_no_cookie_for_guests() {
    let empty = ok(r#"{"previousPageCursor":null,"nextPageCursor":null,"data":[]}"#);
    let (base, reqs) = serve(vec![empty.clone(), empty.clone(), empty]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");
    let asks = [
        (ServerOrder::OccupancyAsc, None, false, 10, "OccupancyAsc&excludeFullGames=false&limit=10"),
        (ServerOrder::Recommended, Some(&cookie), true, 50, "Recommended&excludeFullGames=true&limit=50"),
        (ServerOrder::BestLatency, Some(&cookie), false, 100, "BestLatency&excludeFullGames=false&limit=100"),
    ];
    for (order, cookie, exclude_full, limit, query) in asks {
        // An empty cursor is no cursor.
        let page = c.servers_public(3, cookie, 920587237, order, exclude_full, limit, Some("")).await.unwrap();
        assert_eq!(page, ServerPage { servers: vec![], next_cursor: None });
        let req = reqs.recv().unwrap();
        assert_eq!(first_line(&req), format!("{SERVERS}?orderBy={query} HTTP/1.1"));
        assert_eq!(has(&req, "\r\ncookie:"), cookie.is_some(), "{req}");
    }
}

#[tokio::test]
async fn servers_public_rejects_other_page_sizes_without_a_call() {
    let (base, reqs) = serve(vec![]);
    let (c, _) = client(&base);
    for limit in [0, 1, 20, 99, 200] {
        let r = c.servers_public(0, None, 920587237, ServerOrder::OccupancyDesc, true, limit, None).await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{limit}");
    }
    assert!(reqs.try_recv().is_err());
}

#[tokio::test]
async fn servers_public_guest_sorts_say_to_pick_an_account() {
    let guest = fixture("servers-v2-public-bestlatency-unauth.json");
    let bad_limit = fixture("servers-v1-invalid-limit20.json");
    let (base, _reqs) = serve(vec![reply("400 Bad Request", &[], &guest), reply("400 Bad Request", &[], &bad_limit)]);
    let (c, _) = client(&base);
    let r = c.servers_public(0, None, 920587237, ServerOrder::BestLatency, true, 100, None).await;
    assert!(matches!(r, Err(AppError::Invalid(m)) if m.starts_with("Pick an account to sort by")));
    // Any other 400 stays a plain Roblox error.
    let r = c.servers_public(0, None, 920587237, ServerOrder::OccupancyDesc, true, 100, None).await;
    assert!(is_http(r.unwrap_err(), "400"));

    // Code 7 means "guest" only on the server list.
    let (base, _reqs) = serve(vec![reply("400 Bad Request", &[], &guest)]);
    let (c, _) = client(&base);
    assert!(is_http(c.presence(1, &Secret::new("OLD"), &[1]).await.unwrap_err(), "400"));
}

#[test]
fn server_list_parsing_is_lenient() {
    // A real page: guests get fps and friendCount but no ping; players / playerTokens ignored.
    let list: ServerList = json(fixture("servers-v2-public-occupancyasc-limit100.json").as_bytes()).unwrap();
    let rows = list.data.unwrap();
    assert_eq!(rows.len(), 100);
    let first = &rows[0];
    assert_eq!((first.id.as_deref(), first.playing, first.max_players), (Some("037b10e2-cec9-45cd-a836-2929124af417"), Some(1), Some(35)));
    assert_eq!((first.fps, first.ping, first.friend_count), (Some(60.008926), None, Some(0)));
}

#[tokio::test]
async fn servers_public_drops_rows_without_id_or_counts() {
    let body = r#"{"nextPageCursor":"","gameJoinRestricted":false,"data":[
        {"id":"aaaaaaaa-0000-4000-8000-000000000001","maxPlayers":20,"playing":3,"fps":null,"ping":87,
         "friendCount":2,"pingSignalLevel":"Low","isOfficiallyLicensed":true,"players":[{"id":1}]},
        {"maxPlayers":20,"playing":3},
        {"id":null,"maxPlayers":20,"playing":3},
        {"id":"","maxPlayers":20,"playing":3},
        {"id":"aaaaaaaa-0000-4000-8000-000000000002","playing":3},
        {"id":"aaaaaaaa-0000-4000-8000-000000000003","maxPlayers":20},
        {"id":"aaaaaaaa-0000-4000-8000-000000000004","maxPlayers":8,"playing":0}]}"#;
    let (base, _reqs) = serve(vec![ok(body), ok(r#"{"data":null}"#)]);
    let (c, _) = client(&base);
    let page = c.servers_public(0, None, 920587237, ServerOrder::OccupancyDesc, false, 10, None).await.unwrap();
    let full = GameServer {
        id: "aaaaaaaa-0000-4000-8000-000000000001".into(),
        playing: 3,
        max_players: 20,
        fps: None,
        ping: Some(87),
        friend_count: Some(2),
    };
    let bare = GameServer {
        id: "aaaaaaaa-0000-4000-8000-000000000004".into(),
        playing: 0,
        max_players: 8,
        fps: None,
        ping: None,
        friend_count: None,
    };
    assert_eq!(page, ServerPage { servers: vec![full, bare], next_cursor: None });
    let empty = c.servers_public(0, None, 920587237, ServerOrder::OccupancyDesc, false, 10, None).await.unwrap();
    assert_eq!(empty, ServerPage { servers: vec![], next_cursor: None });
}

// Game info and private servers.

#[tokio::test]
async fn place_universe_reads_the_id_or_null() {
    let (base, reqs) = serve(vec![
        ok(&fixture("servers-games-fc-universe-2753.json")),
        ok(&fixture("servers-games-fc-universe-invalid.json")),
    ]);
    let (c, _) = client(&base);
    assert_eq!(c.place_universe(2753915549).await.unwrap(), Some(994732206));
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /universes/v1/places/2753915549/universe HTTP/1.1");
    assert!(!has(&req, "\r\ncookie:"));
    assert_eq!(c.place_universe(1).await.unwrap(), None);
    // No such place id at all: no call (a third would fail as Network).
    assert_eq!(c.place_universe(0).await.unwrap(), None);
    assert_eq!(c.place_universe(-5).await.unwrap(), None);
}

#[tokio::test]
async fn games_read_the_browser_fields_leniently() {
    let partial = r#"{"data":[{"id":7,"rootPlaceId":70,"name":null,"creator":null,"playing":null,
        "createVipServersAllowed":true,"universeAvatarType":3},
        {"rootPlaceId":80,"name":"no id"},{"id":9,"name":"no root place"}]}"#;
    let (base, reqs) = serve(vec![ok(&fixture("servers-games-fc-games-2u.json")), ok(partial)]);
    let (c, _) = client(&base);

    let games = c.games(&[994732206, 383310974, 994732206, 0]).await.unwrap();
    let blox = GameDetails {
        universe_id: 994732206,
        root_place_id: 2753915549,
        name: "Blox Fruits".into(),
        creator: "Gamer Robot Inc".into(),
        playing: 193096,
        visits: 65079604670,
        max_players: 12,
        private_servers: false,
        favourites: 20119446,
        created: Some("2019-01-16T03:29:19.433Z".into()),
        updated: Some("2026-10-22T17:28:11.337Z".into()),
        genre: Some("RPG".into()),
        subgenre: Some("Action RPG".into()),
        group_id: Some(4372130),
        avatar_type: Some("MorphToR15".into()),
        copying: Some(false),
    };
    assert_eq!(games[0], blox);
    assert_eq!((games[1].root_place_id, games[1].creator.as_str(), games[1].max_players), (920587237, "Uplift Games", 35));
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /v1/games?universeIds=383310974,994732206 HTTP/1.1");
    assert!(!has(&req, "\r\ncookie:"));

    // Nulls default, rows without id or root place are dropped.
    let bare = GameDetails { universe_id: 7, root_place_id: 70, private_servers: true, ..Default::default() };
    assert_eq!(c.games(&[7, 8, 9]).await.unwrap(), [bare]);
    assert!(c.games(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn games_chunk_at_50_and_root_places_build_on_them() {
    let (base, reqs) = serve(vec![ok(r#"{"data":[{"id":1,"rootPlaceId":10,"name":"One"}]}"#), ok(r#"{"data":[]}"#)]);
    let (c, _) = client(&base);
    let ids: Vec<i64> = (1..=51).collect();
    assert_eq!(c.universe_root_places(&ids).await.unwrap(), HashMap::from([(1, (10, "One".to_string()))]));
    let want = |r: std::ops::RangeInclusive<i64>| format!("GET /v1/games?universeIds={} HTTP/1.1", csv(&r.collect::<Vec<_>>()));
    assert_eq!(first_line(&reqs.recv().unwrap()), want(1..=50));
    assert_eq!(first_line(&reqs.recv().unwrap()), want(51..=51));
}

#[tokio::test]
async fn place_icons_match_by_target_id_and_keep_only_completed() {
    let mixed = r#"{"data":[{"targetId":30,"state":"Completed","imageUrl":"https://tr.rbxcdn.com/c"},
        {"targetId":10,"state":"Pending","imageUrl":""},{"targetId":20,"state":"Blocked","imageUrl":"https://tr.rbxcdn.com/p"},
        {"targetId":40,"state":"Completed","imageUrl":""},{"targetId":50,"state":"Error","imageUrl":null}]}"#;
    let (base, reqs) = serve(vec![ok(&fixture("servers-games-fc-place-gameicons.json")), ok(mixed)]);
    let (c, _) = client(&base);

    let icons = c.place_icons(&[920587237, 2753915549]).await.unwrap();
    assert_eq!(icons.len(), 2);
    assert!(icons[&2753915549].starts_with("https://tr.rbxcdn.com/180DAY-774ec145"));
    assert!(icons[&920587237].starts_with("https://tr.rbxcdn.com/180DAY-4dd71502"));
    let req = reqs.recv().unwrap();
    let query = "returnPolicy=PlaceHolder&size=150x150&format=Png&isCircular=false";
    assert_eq!(first_line(&req), format!("GET /v1/places/gameicons?placeIds=920587237,2753915549&{query} HTTP/1.1"));
    assert!(!has(&req, "\r\ncookie:"));

    // Pending is not retried here: no icon is shown instead.
    let icons = c.place_icons(&[10, 20, 30, 40, 50]).await.unwrap();
    assert_eq!(icons, HashMap::from([(30, "https://tr.rbxcdn.com/c".to_string())]));
}

const ACCESS: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";

#[tokio::test]
async fn private_servers_send_the_cookie_and_keep_only_guid_secrets() {
    use crate::model::{PrivateServer, PrivateServerPage};
    let body = format!(
        r#"{{"previousPageCursor":null,"nextPageCursor":"NEXT+/=","gameJoinRestricted":true,"data":[
        {{"id":"{JOB}","maxPlayers":12,"playing":3,"playerTokens":["t"],"players":[],"fps":59.9,"ping":40,
          "name":"Mine","vipServerId":111,"accessCode":"{ACCESS}","owner":{{"id":5,"name":"me","displayName":"Me"}}}},
        {{"maxPlayers":12,"playing":0,"name":"Closed","vipServerId":222,"owner":{{"id":6,"name":"friend"}}}},
        {{"id":"not-a-guid","name":"Odd","vipServerId":333,"accessCode":"1+placelauncherurl:x"}},
        {{"name":"No vip id","accessCode":"{ACCESS}"}}]}}"#
    );
    let last = r#"{"nextPageCursor":"","data":null}"#;
    let (base, reqs) = serve(vec![ok(&body), ok(last)]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");

    let page = c.private_servers(4, &cookie, 920587237, Some("abc+/=")).await.unwrap();
    let server = |vip_server_id, name: &str, owner: Option<(i64, &str)>, (playing, max_players), job: Option<&str>, code: Option<&str>| {
        PrivateServer {
            vip_server_id,
            name: name.into(),
            owner_id: owner.map(|o| o.0),
            owner_name: owner.map(|o| o.1.into()),
            playing,
            max_players,
            job_id: job.map(Into::into),
            access_code: code.map(Into::into),
        }
    };
    let want = vec![
        server(111, "Mine", Some((5, "me")), (3, 12), Some(JOB), Some(ACCESS)),
        server(222, "Closed", Some((6, "friend")), (0, 12), None, None),
        server(333, "Odd", None, (0, 0), None, None),
    ];
    assert_eq!(page, PrivateServerPage { servers: want, next_cursor: Some("NEXT+/=".into()), join_restricted: true });
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /v1/games/920587237/private-servers?sortOrder=Desc&excludeFullGames=false&cursor=abc%2B%2F%3D HTTP/1.1");
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=OLD\r\n"));

    // First page: no query at all; an empty next cursor is the last page.
    let page = c.private_servers(4, &cookie, 920587237, Some("")).await.unwrap();
    assert_eq!(page, PrivateServerPage { servers: vec![], next_cursor: None, join_restricted: false });
    assert_eq!(first_line(&reqs.recv().unwrap()), "GET /v1/games/920587237/private-servers?sortOrder=Desc&excludeFullGames=false HTTP/1.1");
}

#[tokio::test]
async fn private_servers_without_a_valid_cookie_is_cookie_invalid() {
    let (base, _reqs) = serve(vec![reply("401 Unauthorized", &[], &fixture("private-servers-unauth.json"))]);
    let (c, _) = client(&base);
    let r = c.private_servers(4, &Secret::new("OLD"), 920587237, None).await;
    assert!(matches!(r, Err(AppError::CookieInvalid)));
}

#[tokio::test]
async fn vip_server_reads_leniently_and_never_keeps_secrets() {
    use crate::model::{AllowedUser, PrivateServerSettings};
    let body = format!(
        r#"{{"id":9,"name":"Mine","game":{{"id":7,"name":"G","rootPlace":{{"id":70}}}},"joinCode":"{ACCESS}","active":true,
        "link":"https://www.roblox.com/share?code={ACCESS}","accessCode":"{ACCESS}",
        "subscription":{{"active":false,"expired":false,"expirationDate":"2026-12-01T00:00:00Z","price":100,"canRenew":true}},
        "permissions":{{"clanAllowed":false,"friendsAllowed":true,"users":[{{"id":3,"name":"alt","displayName":"Alt"}},{{"name":"no id"}}]}}}}"#
    );
    let (base, reqs) = serve(vec![ok(&body), ok("{}")]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");

    let s = c.vip_server(4, &cookie, 9).await.unwrap();
    let want = PrivateServerSettings {
        vip_server_id: 9,
        name: "Mine".into(),
        active: true,
        friends_allowed: true,
        allowed_users: vec![AllowedUser { user_id: 3, username: "alt".into(), display_name: "Alt".into() }],
        renews: false,
        expired: false,
        expires: Some("2026-12-01T00:00:00Z".into()),
        price: Some(100),
    };
    assert_eq!(s, want);
    assert!(!serde_json::to_string(&s).unwrap().contains(ACCESS));
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "GET /v1/vip-servers/9 HTTP/1.1");
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=OLD\r\n"));

    // Nothing but the id known: everything off / empty.
    let bare = c.vip_server(4, &cookie, 9).await.unwrap();
    assert_eq!(bare, PrivateServerSettings { name: "".into(), active: false, friends_allowed: false, allowed_users: vec![], expires: None, price: None, ..want });
}

#[tokio::test]
async fn vip_server_update_sends_only_the_set_parts_after_a_csrf_retry() {
    use crate::model::PrivateServerPatch;
    let (base, reqs) = serve(vec![csrf_403(), ok("{}"), ok("{}"), ok("{}")]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");

    let patch = PrivateServerPatch {
        name: Some("  New name ".into()),
        new_join_code: Some(true),
        users_to_add: Some(vec![3, 0, 3]),
        users_to_remove: Some(vec![]),
        ..Default::default()
    };
    c.vip_server_update(4, &cookie, 9, &patch).await.unwrap();
    let (first, retried, permissions) = (reqs.recv().unwrap(), reqs.recv().unwrap(), reqs.recv().unwrap());
    assert!(!has(&first, "x-csrf-token"));
    assert_eq!(first_line(&retried), "PATCH /v1/vip-servers/9 HTTP/1.1");
    assert!(has(&retried, "\r\nx-csrf-token: TOK\r\n"));
    assert_eq!(body_of(&retried), serde_json::json!({ "name": "New name", "newJoinCode": true }));
    assert_eq!(first_line(&permissions), "PATCH /v1/vip-servers/9/permissions HTTP/1.1");
    assert_eq!(body_of(&permissions), serde_json::json!({ "usersToAdd": [3] }));

    // Only the server part set: no permissions call. `newJoinCode: false` is no change.
    let patch = PrivateServerPatch { active: Some(false), new_join_code: Some(false), ..Default::default() };
    c.vip_server_update(4, &cookie, 9, &patch).await.unwrap();
    let req = reqs.recv().unwrap();
    assert_eq!((first_line(&req), body_of(&req)), ("PATCH /v1/vip-servers/9 HTTP/1.1", serde_json::json!({ "active": false })));
}

#[tokio::test]
async fn vip_server_update_without_changes_or_with_a_blank_name_makes_no_call() {
    use crate::model::PrivateServerPatch;
    // No canned answer: any call fails as Network.
    let (base, _reqs) = serve(vec![]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");
    let empty = PrivateServerPatch { users_to_add: Some(vec![0]), new_join_code: Some(false), ..Default::default() };
    c.vip_server_update(4, &cookie, 9, &empty).await.unwrap();
    let blank = PrivateServerPatch { name: Some(" \t ".into()), friends_allowed: Some(true), ..Default::default() };
    assert!(matches!(c.vip_server_update(4, &cookie, 9, &blank).await, Err(AppError::Invalid(_))));
    assert!(matches!(c.vip_server_buy(4, &cookie, 7, "  ", 100, ACCESS).await, Err(AppError::Invalid(_))));
    assert!(matches!(c.vip_server_buy(4, &cookie, 7, "Mine", 100, "").await, Err(AppError::Internal(_))));
}

#[tokio::test]
async fn vip_server_subscription_and_buy_bodies() {
    let (base, reqs) = serve(vec![ok("{}"), ok("{}"), ok(&format!(r#"{{"id":9,"joinCode":"{ACCESS}"}}"#))]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");

    c.vip_server_subscription(4, &cookie, 9, true, 100).await.unwrap();
    c.vip_server_subscription(4, &cookie, 9, false, 100).await.unwrap();
    for active in [true, false] {
        let req = reqs.recv().unwrap();
        assert_eq!(first_line(&req), "PATCH /v1/vip-servers/9/subscription HTTP/1.1");
        assert_eq!(body_of(&req), serde_json::json!({ "active": active, "price": 100 }));
    }

    c.vip_server_buy(4, &cookie, 7, " Mine ", 100, ACCESS).await.unwrap();
    let req = reqs.recv().unwrap();
    assert_eq!(first_line(&req), "POST /v1/games/vip-servers/7 HTTP/1.1");
    assert!(has(&req, "\r\ncookie: .ROBLOSECURITY=OLD\r\n"));
    let want = serde_json::json!({ "name": "Mine", "expectedPrice": 100, "isPurchaseConfirmed": true, "idempotencyKey": ACCESS });
    assert_eq!(body_of(&req), want);
}

#[tokio::test]
async fn vip_server_refusals_map_to_cookie_invalid_and_forbidden() {
    let not_owner = || reply("403 Forbidden", &[], r#"{"errors":[{"code":0,"message":"Authorization has been denied for this request."}]}"#);
    let (base, _reqs) = serve(vec![reply("401 Unauthorized", &[], &fixture("private-servers-unauth.json")), not_owner(), not_owner()]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");
    assert!(matches!(c.vip_server(4, &cookie, 9).await, Err(AppError::CookieInvalid)));
    // A 403 without a CSRF token, even with Roblox's text: not the owner (the command words it so).
    assert!(c.vip_server_subscription(4, &cookie, 9, false, 100).await.unwrap_err().is_forbidden());
    assert!(c.vip_server(4, &cookie, 9).await.unwrap_err().is_forbidden());
}

#[tokio::test]
async fn vip_server_refusals_quote_robloxs_own_text() {
    let (base, _reqs) = serve(vec![
        reply("400 Bad Request", &[], r#"{"errors":[{"code":12,"message":"The price\n is wrong."}]}"#),
        reply("400 Bad Request", &[], "{}"),
        reply("403 Forbidden", &[], r#"{"errors":[{"code":2,"message":"Not friends."}]}"#),
        reply("500 Internal Server Error", &[], r#"{"errors":[{"message":"Oops"}]}"#),
    ]);
    let (c, _) = client(&base);
    let cookie = Secret::new("OLD");
    let text = |r: crate::error::Result<()>| match r {
        Err(AppError::Invalid(m)) => m,
        other => panic!("{:?}", other.err()),
    };
    assert!(text(c.vip_server_buy(4, &cookie, 7, "Mine", 99, ACCESS).await).ends_with("The price is wrong."));
    // No text: the purchase still reads as refused, not as "HTTP 400".
    assert!(text(c.vip_server_buy(4, &cookie, 7, "Mine", 99, ACCESS).await).contains("charged nothing"));
    let patch = crate::model::PrivateServerPatch { users_to_add: Some(vec![5]), ..Default::default() };
    assert!(text(c.vip_server_update(4, &cookie, 9, &patch).await).ends_with("Not friends."));
    // A 5xx may have gone through: it stays a Roblox error for the UI to treat as unsure.
    assert!(matches!(c.vip_server_buy(4, &cookie, 7, "Mine", 100, ACCESS).await, Err(AppError::Roblox(_))));
}
