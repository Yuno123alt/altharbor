//! A report to send when something goes wrong: versions, the performance settings, and the end of
//! AltHarbor's log and of the Roblox client logs that matter, cleaned line by line (`redact`). Built
//! only when asked for, and it only goes where the user copies or saves it.

use std::sync::{LazyLock, RwLock};
use regex::Regex;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::instances::logwatch::SENSITIVE;

/// For the clipboard (a chat message takes little more) and for a file.
pub const FOR_CLIPBOARD: usize = 60 * 1024;
pub const FOR_FILE: usize = 500 * 1024;
const ROALT_LINES: usize = 500;
const ROBLOX_LINES: usize = 300;
/// How much of the end of a log is read.
const TAIL_BYTES: u64 = 4 << 20;
/// More words that mark a line not to share, on top of what the log watcher never reports.
const ALSO_SENSITIVE: [&str; 6] = ["authorization", "bearer", "joinscript", "webhook", "password", "token"];

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"(?ix)(?:github_pat_|gh[pousr]_)[a-z0-9_]+ | (?-i:\b[23456789ABCDEFGHJKMNPQRSTUVWXYZ]{3}(?:[-\x20]?[23456789ABCDEFGHJKMNPQRSTUVWXYZ]{3}){2}\b) | [\w.%+-]+@[\w.-]+\.[a-z]{2,}"
).unwrap());
static NAMES: RwLock<Cleaner> = RwLock::new(Cleaner { names: None });

struct Cleaner { names: Option<Regex> }

impl Cleaner {
    fn new(names: &[String]) -> Self {
        // Whole words only where a name starts or ends with a word character: an alias such as "a" or "Main"
        // must not mask every word that contains it.
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let mut escaped: Vec<_> = names
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (b, e) = (if word(s.chars().next()) { r"\b" } else { "" }, if word(s.chars().last()) { r"\b" } else { "" });
                format!("{b}{}{e}", regex::escape(s))
            })
            .collect();
        escaped.sort_by_key(|s| std::cmp::Reverse(s.len()));
        escaped.dedup();
        let names = (!escaped.is_empty()).then(|| Regex::new(&format!("(?i:{})", escaped.join("|"))));
        // Withhold the whole line if the name set exceeds the regex size limit.
        Self { names: names.map(|r| r.unwrap_or_else(|_| Regex::new("(?s).+").unwrap())) }
    }

    fn line(&self, line: &str) -> Option<String> {
        let out = redact(line)?;
        Some(match &self.names {
            Some(names) => names.replace_all(&out, "…").into_owned(),
            None => out,
        })
    }

    fn text(&self, text: &str) -> String {
        text.lines().map(|line| self.line(line).unwrap_or_else(|| "…".into())).collect::<Vec<_>>().join("\n")
    }
}

pub fn set_accounts(accounts: &[crate::model::AccountSummary]) {
    let names = accounts.iter().flat_map(|a| [a.username.clone(), a.display_name.clone(), a.alias.clone()]).collect::<Vec<_>>();
    *NAMES.write().unwrap_or_else(|e| e.into_inner()) = Cleaner::new(&names);
}

pub fn safe_text(text: &str) -> String {
    NAMES.read().unwrap_or_else(|e| e.into_inner()).text(text)
}

/// A line with what shouldn't leave this PC masked; None when all of it must stay (pure).
pub fn redact(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if lower.contains("_|warning:") || lower.contains("recovery_code") || lower.contains("recovery code") || SENSITIVE.iter().chain(&ALSO_SENSITIVE).any(|w| lower.contains(w)) {
        return None;
    }
    let mut out = mask_user_folder(line);
    for field in ["userid:", "user_id:", "user id:"] {
        out = mask_after(&out, field);
    }
    out = mask_after(&out, "sid:");
    Some(PRIVATE.replace_all(&mask_uuids(&mask_ipv4(&mask_queries(&out))), "…").into_owned())
}

/// Ids shaped 8-4-4-4-12 to `…`: a job id with its place id is enough to find that exact server.
fn mask_uuids(line: &str) -> String {
    let is_uuid = |s: &[u8]| s.len() == 36 && s.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() });
    let (mut out, mut rest) = (String::new(), line);
    while rest.len() >= 36 {
        match (0..=rest.len() - 36).find(|&i| is_uuid(&rest.as_bytes()[i..i + 36])) {
            Some(i) => {
                out.push_str(&rest[..i]);
                out.push('…');
                rest = &rest[i + 36..];
            }
            None => break,
        }
    }
    out + rest
}

/// Where `key` (lowercase ASCII) first is in `text`, ignoring ASCII case.
fn find_ascii_ci(text: &str, key: &str) -> Option<usize> {
    text.as_bytes().windows(key.len()).position(|w| w.eq_ignore_ascii_case(key.as_bytes()))
}

/// `C:\Users\name\x` to `C:\Users\…\x`, for every such path.
fn mask_user_folder(line: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    // Only as far as the next match: the whole line for every match is quadratic on a long one.
    while let Some(i) = [find_ascii_ci(rest, r"\users\"), find_ascii_ci(rest, "/users/")].into_iter().flatten().min() {
        let (head, tail) = rest.split_at(i + r"\users\".len());
        out.push_str(head);
        // `{:?}` doubles the backslashes.
        let sep = tail.len() - tail.trim_start_matches(['\\', '/']).len();
        out.push_str(&tail[..sep]);
        out.push('…');
        let tail = &tail[sep..];
        // A user name can have spaces, so a space doesn't end it: masking too much is the safe way.
        rest = &tail[tail.find(['\\', '/', '"', ',']).unwrap_or(tail.len())..];
    }
    out + rest
}

/// What follows `key` (case-insensitive), up to a space or comma, masked.
fn mask_after(line: &str, key: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    while let Some(i) = find_ascii_ci(rest, key) {
        let (head, tail) = rest.split_at(i + key.len());
        out.push_str(head);
        out.push('…');
        let value = tail.trim_start();
        rest = &value[value.find([' ', ',']).unwrap_or(value.len())..];
    }
    out + rest
}

/// A URL's query (`?…`) dropped: tokens travel there.
fn mask_queries(line: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    while let Some(i) = rest.find("http") {
        let end = rest[i..].find([' ', '"', '\'']).map_or(rest.len(), |e| i + e);
        let url = &rest[i..end];
        out.push_str(&rest[..i]);
        out.push_str(url.find('?').map_or(url, |q| &url[..=q]));
        if url.contains('?') {
            out.push('…');
        }
        rest = &rest[end..];
    }
    out + rest
}

/// Dotted quads to `x.x.x.x`; a version like 0.745.0.7451137 has too long a part to be one.
fn mask_ipv4(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let len = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        let token = &rest[..len];
        let parts: Vec<&str> = token.split('.').collect();
        let is_ip = parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.parse::<u16>().is_ok_and(|n| n <= 255));
        out.push_str(if is_ip { "x.x.x.x" } else { token });
        rest = &rest[len..];
    }
    out + rest
}

/// The last `max` lines of the file, each through `redact` and with `names` masked; empty when it
/// can't be read.
pub fn clean_tail(path: &Path, max: usize, names: &[String]) -> Vec<String> {
    let read = || -> std::io::Result<String> {
        let mut f = std::fs::File::open(path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let text = read().inspect_err(|e| log::debug!("diagnostics: {} not read: {e}", path.display())).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let cleaner = Cleaner::new(names);
    lines[lines.len().saturating_sub(max)..].iter().filter_map(|l| cleaner.line(l)).collect()
}

/// The sections under `max` bytes in all: each gets an equal share and keeps its newest lines
/// (pure). A section using less leaves its share to no one: simple, and it stays under.
fn compose(head: &str, sections: &[(String, Vec<String>)], max: usize) -> String {
    let share = max.saturating_sub(head.len()) / sections.len().max(1);
    let mut out = head.to_owned();
    for (title, lines) in sections {
        let (mut kept, mut used) = (Vec::new(), title.len() + 6);
        for l in lines.iter().rev() {
            used += l.len() + 1;
            if used > share {
                break;
            }
            kept.push(l.as_str());
        }
        kept.reverse();
        out.push_str(&format!("\n== {title}\n"));
        for l in kept {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Everything the report is made of: read once on a background thread.
pub struct Sources {
    pub head: String,
    pub app_log: std::path::PathBuf,
    pub roblox_logs: Vec<std::path::PathBuf>,
    /// Account and favourite names, kept out of the logs' text.
    pub names: Vec<String>,
}

pub fn report(src: &Sources, max: usize) -> String {
    let mut sections = vec![("AltHarbor log".to_owned(), clean_tail(&src.app_log, ROALT_LINES, &src.names))];
    for (n, log) in src.roblox_logs.iter().enumerate() {
        sections.push((format!("Roblox log {}", n + 1), clean_tail(log, ROBLOX_LINES, &src.names)));
    }
    compose(&Cleaner::new(&src.names).text(&src.head), &sections, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests that set the global name list take this first: tests run in parallel.
    static NAMES_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn preserves_update_messages_while_masking_private_values() {
        for line in ["e2e: release 0.2.0 verified and staged; installing", "update requested by user", "unchecked"] {
            assert_eq!(redact(line).as_deref(), Some(line));
        }
        for value in ["ABC-DEF-GHJ", "ABCDEFGHJ", "ABC DEF GHJ", "github_pat_example", "ghp_example",
            "GITHUB_PAT_example", "GHP_example", "Example@Example.INVALID"] {
            assert_eq!(redact(value).as_deref(), Some("…"));
        }
    }

    #[test]
    fn keeps_secrets_and_names_out() {
        for bad in [
            "x gameinfo:abc",
            "x authentication ticket here",
            "Cookie: .ROBLOSECURITY=abc",
            "placelauncherurl:https://x",
            "Authorization: Bearer abc",
            "posting to https://discord.com/api/webhooks/1/token",
        ] {
            assert_eq!(redact(bad), None, "{bad}");
        }
        assert_eq!(redact(r"load C:\Users\Marco\AppData\Local\Roblox\x.log").unwrap(), r"load C:\Users\…\AppData\Local\Roblox\x.log");
        assert_eq!(redact(r"a C:\USERS\Bob\x b C:\Users\Amy").unwrap(), r"a C:\USERS\…\x b C:\Users\…");
        assert_eq!(redact("load time userid:123456, sid:abc-def, place 7").unwrap(), "load time userid:…, sid:…, place 7");
        assert_eq!(redact("GET https://games.roblox.com/v1/x?id=5&t=abc failed").unwrap(), "GET https://games.roblox.com/v1/x?… failed");
        assert_eq!(redact("Joining at 128.116.1.2 now").unwrap(), "Joining at x.x.x.x now");
        assert_eq!(redact("client 0.745.0.7451137 started").unwrap(), "client 0.745.0.7451137 started", "a version stays");
        assert_eq!(redact("plain line").unwrap(), "plain line");
        assert_eq!(redact(r"load C:\Users\Marco Rossi\x").unwrap(), r"load C:\Users\…\x", "a name with a space");
        assert_eq!(
            redact("! Joining game '0d6c3f4e-5b2a-4c1d-9e8f-7a6b5c4d3e2f' place 7 at 1.2.3.4").unwrap(),
            "! Joining game '…' place 7 at x.x.x.x"
        );
        assert_eq!(Cleaner::new(&["MyAlt".into()]).text("MyAlt is running"), "… is running");
    }

    #[test]
    fn a_short_name_masks_only_itself_not_every_word_containing_it() {
        let c = Cleaner::new(&["a".into(), "Main".into(), "Deck One".into(), "x.y".into(), "Ace!".into()]);
        assert_eq!(c.text("Launching a: domain main account remained"), "Launching …: domain … account remained");
        assert_eq!(c.text("(Main) and MAIN, Deck One's alt; x.y joined"), "(…) and …, …'s alt; … joined");
        assert_eq!(c.text("Mainland Decker x.yz"), "Mainland Decker x.yz", "inside a longer word is not the name");
        assert_eq!(c.text("Ace!x"), "…x", "a name with a non-word end matches by its text");
    }

    /// Over this PC's real Roblox logs: `cargo test -- --ignored redacts_real_logs --nocapture`.
    #[test]
    #[ignore]
    fn redacts_real_logs() {
        let dir = crate::instances::logwatch::logs_dir().unwrap();
        let (mut total, mut kept) = (0, 0);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            for line in String::from_utf8_lossy(&bytes).lines() {
                total += 1;
                let Some(clean) = redact(line) else { continue };
                kept += 1;
                let lower = clean.to_ascii_lowercase();
                for bad in ["gameinfo", "roblosecurity", "ticket", "cookie", r"\users\n\"] {
                    assert!(!lower.contains(bad), "{bad} in: {clean}");
                }
            }
        }
        println!("REDACTED {kept} of {total} lines kept");
        assert!(total > 0);
    }

    #[test]
    fn disk_debug_copy_and_report_remove_the_same_private_fields() {
        let _one = NAMES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let names = vec!["PixelAlt".to_string()];
        *NAMES.write().unwrap() = Cleaner::new(&names);
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join("sample.log");
        let inputs = ["ghp_FAKEvalue", "github_pat_FAKEvalue", "gho_FAKEvalue", "ghs_FAKEvalue",
            ".ROBLOSECURITY=FAKEvalue", "recovery_code=FAKEvalue", "ABC-DEF-234", "ABC DEF 234", "ABCDEF234", "user_id:\t654321", "password: FAKEvalue",
            "tester@example.invalid", r"C:\Users\FakePerson\logs", "C:/Users/FakePerson/logs", "userid:  123456", "pixelALT"];
        let input = inputs.join("\n");
        std::fs::write(&log, safe_text(&input)).unwrap();
        let disk = std::fs::read_to_string(&log).unwrap();
        // An older installation may have already written the unsanitized text.
        std::fs::write(&log, &input).unwrap();
        let src = Sources { head: "head".into(), app_log: log, roblox_logs: vec![], names };
        for output in [disk, crate::commands::debug_copy_text(input), report(&src, FOR_FILE)] {
            for secret in ["FAKEvalue", "ABC-DEF-234", "ABC DEF 234", "ABCDEF234", "tester@", "FakePerson", "123456", "654321", "pixelALT"] {
                assert!(!output.contains(secret), "synthetic field survived: {secret}");
            }
        }
        *NAMES.write().unwrap() = Cleaner::new(&[]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sessions_launch_report_keeps_the_failure_and_masks_the_private_parts() {
        // The shape of Sessions' "Copy diagnostic report" (recovery.ts), with planted fictional values in
        // the free-text reasons, which come from the backend and may carry anything.
        let _one = NAMES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        *NAMES.write().unwrap() = Cleaner::new(&["lantern_deck1".to_string(), "Deck One Planted".to_string()]);
        let report = [
            "Launch report",
            "Launch: batch, still running",
            "Destination: private server in place 6201457734 (link withheld)",
            "Account 1: failed, account status valid",
            r"  Reason: Join refused for Deck One Planted (@lantern_deck1); log C:\Users\Mira Okafor\AppData\Local\Roblox\logs\0.log",
            "  Reason: server 3f2a9c1e-7b4d-4e8a-9c21-5d6e7f8a9b0c via https://www.roblox.com/share?code=PLANTEDcode99&type=Server",
            "  Reason: sign-in token PLANTEDtoken123 was refused",
            "  Reason: .ROBLOSECURITY=_|WARNING:-DO-NOT-SHARE-THIS.--PLANTEDcookie",
            "  Reason: password hunter2PLANTED rejected",
            "  Reason: privateServerLinkCode=48213977405126993018241",
        ]
        .join("\n");
        let out = crate::commands::debug_copy_text(report);
        for secret in ["lantern_deck1", "Deck One Planted", "Mira Okafor", "3f2a9c1e", "PLANTEDcode99", "PLANTEDtoken123", "PLANTEDcookie", "hunter2PLANTED", "48213977405126993018241"] {
            assert!(!out.contains(secret), "planted value survived: {secret}\n{out}");
        }
        for kept in ["Account 1: failed, account status valid", "Join refused for", "place 6201457734", "www.roblox.com/share?"] {
            assert!(out.contains(kept), "the failure must still be explained: {kept}\n{out}");
        }
        *NAMES.write().unwrap() = Cleaner::new(&[]);
    }

    #[test]
    fn stays_under_the_limit_keeping_the_newest_lines() {
        let lines: Vec<String> = (0..1000).map(|i| format!("line {i}")).collect();
        let out = compose("head\n", &[("a".into(), lines.clone()), ("b".into(), lines)], 2000);
        assert!(out.len() <= 2000, "{}", out.len());
        assert!(out.starts_with("head\n") && out.contains("line 999") && !out.contains("line 0\n"));
        assert!(compose("h", &[], 10).starts_with('h'));
    }
}
