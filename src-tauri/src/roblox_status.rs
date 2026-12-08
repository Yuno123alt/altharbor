//! Roblox's status page, only when the user presses Check (Settings > About): one GET of api.status.io for
//! the page status.roblox.com is built on. Nothing is sent but the request itself (no account, id or cookie),
//! and nothing is polled or kept. Status.io isn't part of Roblox; the answer is Roblox's own status page.

use std::time::Duration;

use reqwest::redirect::Policy;
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::model::RobloxStatus;

/// status.roblox.com's page on Status.io (the `x-status-page-id` that page sends).
const URL: &str = "https://api.status.io/1.0/status/59db90dbcdeb2f04dadcf16d";
/// The answer is about 6 KB.
const MAX_BODY: usize = 1_000_000;
/// Status.io's code for "Operational"; the others are 200 and up.
const OPERATIONAL: u64 = 100;

/// Asks the status page now.
pub async fn check() -> Result<RobloxStatus> {
    let down = |e: reqwest::Error| AppError::Network(e.without_url().to_string());
    let http = reqwest::Client::builder()
        .user_agent(concat!("AltHarbor/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(down)?;
    let mut resp = http.get(URL).send().await.map_err(down)?;
    if !resp.status().is_success() {
        return Err(AppError::Roblox(format!("status page: HTTP {}", resp.status().as_u16())));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(down)? {
        if out.len() + chunk.len() > MAX_BODY {
            return Err(AppError::Roblox("status page: answer too large".into()));
        }
        out.extend_from_slice(&chunk);
    }
    parse(&String::from_utf8_lossy(&out)).ok_or_else(|| AppError::Roblox("status page: unreadable answer".into()))
}

/// `{result: {status_overall: {status, status_code, updated}, status: [{name, status, status_code,
/// containers: [{name, status, status_code}]}], incidents: [{name}], maintenance: {active, upcoming}}}`.
/// None when the overall status is missing: a page that changed shape says nothing, not "all fine".
fn parse(body: &str) -> Option<RobloxStatus> {
    let v: Value = serde_json::from_str(body).ok()?;
    let r = v.get("result")?;
    let o = r.get("status_overall")?;
    let code = o.get("status_code")?.as_u64()?;
    let text = |x: &Value, k: &str| x.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let names = |x: Option<&Value>| -> Vec<String> { x.and_then(Value::as_array).map(|a| a.iter().map(|i| text(i, "name")).filter(|n| !n.is_empty()).collect()).unwrap_or_default() };
    let down = |x: &Value| x.get("status_code").and_then(Value::as_u64).is_some_and(|c| c != OPERATIONAL);
    let mut problems = Vec::new();
    for c in r.get("status").and_then(Value::as_array).into_iter().flatten() {
        let parts: Vec<String> = c.get("containers").and_then(Value::as_array).into_iter().flatten().filter(|p| down(p)).map(|p| format!("{} > {}: {}", text(c, "name"), text(p, "name"), text(p, "status"))).collect();
        if !parts.is_empty() {
            problems.extend(parts);
        } else if down(c) {
            problems.push(format!("{}: {}", text(c, "name"), text(c, "status")));
        }
    }
    let m = r.get("maintenance");
    let maintenance = [names(m.and_then(|m| m.get("active"))), names(m.and_then(|m| m.get("upcoming")))].concat();
    Some(RobloxStatus { operational: code == OPERATIONAL, overall: text(o, "status"), updated: text(o, "updated"), problems, incidents: names(r.get("incidents")), maintenance })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: &str = r#"{"result":{"status_overall":{"updated":"2026-12-03T22:40:55.249Z","status":"Operational","status_code":100},
        "status":[{"id":"a","name":"Player","updated":"x","status":"Operational","status_code":100,"containers":[{"id":"b","name":"Avatar","updated":"x","status":"Operational","status_code":100}]}],
        "incidents":[],"maintenance":{"active":[],"upcoming":[]}}}"#;

    const DOWN: &str = r#"{"result":{"status_overall":{"updated":"2026-12-06T10:00:00.000Z","status":"Partial Service Disruption","status_code":300},
        "status":[{"id":"a","name":"Player","updated":"x","status":"Partial Service Disruption","status_code":300,"containers":[
            {"id":"b","name":"Avatar","updated":"x","status":"Partial Service Disruption","status_code":300},
            {"id":"c","name":"Chat","updated":"x","status":"Operational","status_code":100}]},
          {"id":"d","name":"User","updated":"x","status":"Operational","status_code":100,"containers":[]}],
        "incidents":[{"name":"Avatar loading is slow","datetime_open":"x"}],
        "maintenance":{"active":[],"upcoming":[{"name":"Database upgrade"}]}}}"#;

    #[test]
    fn all_operational_reads_as_up_with_nothing_listed() {
        let s = parse(UP).expect("parses");
        assert!(s.operational);
        assert_eq!(s.overall, "Operational");
        assert_eq!(s.updated, "2026-12-03T22:40:55.249Z");
        assert!(s.problems.is_empty() && s.incidents.is_empty() && s.maintenance.is_empty());
    }

    #[test]
    fn a_disruption_lists_only_the_parts_that_are_not_operational() {
        let s = parse(DOWN).expect("parses");
        assert!(!s.operational);
        assert_eq!(s.overall, "Partial Service Disruption");
        assert_eq!(s.problems, ["Player > Avatar: Partial Service Disruption"], "Chat and User are fine, so they aren't listed");
        assert_eq!(s.incidents, ["Avatar loading is slow"]);
        assert_eq!(s.maintenance, ["Database upgrade"]);
    }

    #[test]
    fn a_part_that_is_down_with_no_parts_inside_is_listed_by_itself() {
        let body = UP.replace(r#""status":"Operational","status_code":100,"containers""#, r#""status":"Service Disruption","status_code":400,"containers""#);
        assert_eq!(parse(&body).expect("parses").problems, ["Player: Service Disruption"]);
    }

    #[test]
    fn anything_else_is_not_an_answer() {
        assert!(parse("").is_none());
        assert!(parse("<html>Error</html>").is_none());
        assert!(parse(r#"{"result":{}}"#).is_none(), "no overall status: no answer");
        assert!(parse(r#"{"result":{"status_overall":{"status":"Operational"}}}"#).is_none(), "no status code: no answer");
    }
}
