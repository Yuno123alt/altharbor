//! The release channel: a GitHub repository holding only releases. A public one is read with no
//! credentials. A private one is read with a fine-grained token (Contents: read) that you paste once.
//!
//! - The optional token is kept DPAPI-wrapped in its own file, apart from the account vault, and is sent
//!   only in requests this module builds for the API host. reqwest drops `Authorization` when a
//!   redirect changes host (GitHub sends asset downloads to its storage host), and redirects are
//!   followed only to the allowlisted hosts.
//! - Asset URLs are built here from the asset id; URLs in GitHub's answers are never followed.
//! - The exe is streamed to a `.partial` file with progress and cancel, capped at the signed size,
//!   then read back through a write-locked handle and checked (size, SHA-256, PE identity) before
//!   it is renamed to its staged name.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION};
use reqwest::redirect::Policy;
use serde::Deserialize;
use zeroize::Zeroizing;

use super::crypto::{ct_eq, sha256};
use super::manifest::Manifest;
use crate::error::{AppError, Result};

const TOKEN_ENTROPY: &[u8] = b"AltHarbor/update-token/v1";
const MAX_RELEASE_JSON: u64 = 1_000_000;
/// A download that receives nothing for this long is given up (it could otherwise sit until the
/// 30-minute request timeout with every update step refused as busy).
const STALL: Duration = Duration::from_secs(60);
/// Deny-write sharing: nothing can change the file while it is read for checking.
const FILE_SHARE_READ: u32 = 0x1;

/// A GitHub repository holding AltHarbor's releases.
#[derive(Clone, Copy, Debug)]
pub struct Repo {
    pub owner: &'static str,
    pub name: &'static str,
}

/// Where requests go. Production: `https://api.github.com`, redirects only to GitHub's hosts.
pub struct Endpoints {
    pub api: String,
    pub redirect_hosts: &'static [&'static str],
    pub https_only: bool,
}

pub const GITHUB_HOSTS: &[&str] = &["api.github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

impl Endpoints {
    pub fn github() -> Self {
        Endpoints { api: "https://api.github.com".into(), redirect_hosts: GITHUB_HOSTS, https_only: true }
    }
}

/// A fine-grained GitHub token. Never printed: `Debug` shows only that one is there.
pub struct Token(Zeroizing<String>);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

impl Token {
    /// A fine-grained personal access token (`github_pat_…`); anything else is refused unseen.
    pub fn parse(text: &str) -> Result<Token> {
        let t = text.trim();
        let ok = t.starts_with("github_pat_") && (40..=255).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !ok {
            return Err(AppError::Invalid(tr!("That isn't a fine-grained GitHub token (it starts with github_pat_). Nothing was saved.")));
        }
        Ok(Token(Zeroizing::new(t.to_owned())))
    }

    fn bearer(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("Bearer {}", self.0.as_str()))
    }
}

pub fn save_token(path: &Path, t: &Token) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::vault::backup::write_atomic(path, &crate::vault::protect_with(t.0.as_bytes(), TOKEN_ENTROPY)?)
}

pub fn load_token(path: &Path) -> Result<Option<Token>> {
    let blob = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let plain = crate::vault::unprotect_with(&blob, TOKEN_ENTROPY)?;
    let text = std::str::from_utf8(&plain).map_err(|_| AppError::Crypto)?;
    Token::parse(text).map(Some)
}

pub fn clear_token(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub fn client(ep: &Endpoints) -> Result<reqwest::Client> {
    let hosts = ep.redirect_hosts;
    let https_only = ep.https_only;
    reqwest::Client::builder()
        .user_agent(concat!("AltHarbor/", env!("CARGO_PKG_VERSION")))
        .https_only(https_only)
        .redirect(Policy::custom(move |a| {
            let ok_scheme = !https_only || a.url().scheme() == "https";
            if a.previous().len() >= 3 {
                a.error("too many redirects")
            } else if ok_scheme && a.url().host_str().is_some_and(|h| hosts.contains(&h)) {
                a.follow()
            } else {
                log::warn!("update: redirect to a host outside the allowlist refused");
                a.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| {
            log::warn!("update: http client unavailable: {}", e.without_url());
            AppError::Internal(tr!("AltHarbor's HTTP client couldn't start."))
        })
}

/// No path or query (asset URLs carry signed tokens): what went wrong.
fn network(e: reqwest::Error) -> AppError {
    let e = e.without_url();
    log::warn!("update: GitHub request failed: {e}");
    let what = if e.is_timeout() {
        tr!("timed out")
    } else if e.is_connect() {
        tr!("could not connect")
    } else {
        tr!("connection failed")
    };
    AppError::Network(tr!("Couldn't reach GitHub ({what}).", what = what))
}

fn status_error(status: u16) -> AppError {
    log::warn!("update: GitHub answered HTTP {status}");
    match status {
        401 | 403 => AppError::Invalid(tr!("GitHub refused the update token: it may have expired, been revoked, or have no access to the releases repository.")),
        404 => AppError::Invalid(tr!("No AltHarbor release was found, or the update token can't see the releases repository.")),
        _ => AppError::Network(tr!("GitHub answered HTTP {status}.", status = status)),
    }
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct ReleaseJson {
    assets: Vec<Asset>,
}

async fn send(http: &reqwest::Client, url: &str, token: Option<&Token>, accept: &'static str, timeout: Duration) -> Result<reqwest::Response> {
    let mut req = http.get(url);
    if let Some(t) = token {
        req = req.header(AUTHORIZATION, t.bearer().as_str());
    }
    let resp = req
        .header(ACCEPT, accept)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(timeout)
        .send()
        .await
        .map_err(network)?;
    if !resp.status().is_success() {
        return Err(status_error(resp.status().as_u16()));
    }
    Ok(resp)
}

async fn read_capped(mut resp: reqwest::Response, max: u64) -> Result<Vec<u8>> {
    let too_big = || AppError::Network(tr!("GitHub sent more than {kb} KB.", kb = max / 1_000));
    if resp.content_length().is_some_and(|t| t > max) {
        return Err(too_big());
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(network)? {
        if (out.len() + chunk.len()) as u64 > max {
            return Err(too_big());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The latest release's assets.
pub async fn latest(http: &reqwest::Client, ep: &Endpoints, repo: Repo, token: Option<&Token>) -> Result<Vec<Asset>> {
    let url = format!("{}/repos/{}/{}/releases/latest", ep.api, repo.owner, repo.name);
    let body = read_capped(send(http, &url, token, "application/vnd.github+json", Duration::from_secs(20)).await?, MAX_RELEASE_JSON).await?;
    let r: ReleaseJson = serde_json::from_slice(&body).map_err(|_| AppError::Network(tr!("GitHub's answer about the latest release was unreadable.")))?;
    Ok(r.assets)
}

fn asset_url(ep: &Endpoints, repo: Repo, id: u64) -> String {
    format!("{}/repos/{}/{}/releases/assets/{id}", ep.api, repo.owner, repo.name)
}

/// A small asset (manifest, signature), at most `max` bytes.
pub async fn small_asset(http: &reqwest::Client, ep: &Endpoints, repo: Repo, token: Option<&Token>, id: u64, max: u64) -> Result<Vec<u8>> {
    read_capped(send(http, &asset_url(ep, repo, id), token, "application/octet-stream", Duration::from_secs(30)).await?, max).await
}

/// Streams asset `id` into the new file `partial`: exactly `size` bytes or an error (the partial
/// file is then deleted). `progress(done, size)` after each chunk; `cancel` is checked per chunk.
#[expect(clippy::too_many_arguments, reason = "each is a distinct input of one streaming download")]
pub async fn download(
    http: &reqwest::Client,
    ep: &Endpoints,
    repo: Repo,
    token: Option<&Token>,
    id: u64,
    size: u64,
    partial: &Path,
    progress: &(dyn Fn(u64, u64) + Sync),
    cancel: &AtomicBool,
) -> Result<()> {
    let _ = std::fs::remove_file(partial);
    let result = async {
        let mut resp = send(http, &asset_url(ep, repo, id), token, "application/octet-stream", Duration::from_secs(30 * 60)).await?;
        if resp.content_length().is_some_and(|l| l != size) {
            return Err(AppError::Invalid(tr!("The update download was refused: its size doesn't match the signed release information.")));
        }
        let mut file = File::create_new(partial)?;
        let mut done = 0u64;
        let mut quiet_since = std::time::Instant::now();
        loop {
            // Cancel is looked at while waiting too: a connection gone quiet must not ignore it.
            let chunk = match tokio::time::timeout(Duration::from_millis(250), resp.chunk()).await {
                Ok(next) => match next.map_err(network)? {
                    Some(chunk) => chunk,
                    None => break,
                },
                Err(_) if cancel.load(Ordering::SeqCst) => return Err(AppError::Cancelled),
                Err(_) if quiet_since.elapsed() > STALL => return Err(AppError::Network(tr!("The update download ended early. Try again."))),
                Err(_) => continue,
            };
            quiet_since = std::time::Instant::now();
            if cancel.load(Ordering::SeqCst) {
                return Err(AppError::Cancelled);
            }
            done += chunk.len() as u64;
            if done > size {
                return Err(AppError::Invalid(tr!("The update download was refused: its size doesn't match the signed release information.")));
            }
            file.write_all(&chunk)?;
            progress(done, size);
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::Cancelled);
        }
        if done != size {
            return Err(AppError::Network(tr!("The update download ended early. Try again.")));
        }
        file.sync_all()?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(partial);
    }
    result
}

/// Reads `path` through a handle nobody can write through while it is open, and checks it is the
/// exe `m` describes: size, SHA-256 and its own version resource. The handle keeps the lock.
pub fn check_file(path: &Path, m: &Manifest) -> Result<File> {
    let mut f = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path)?;
    let mut bytes = Vec::with_capacity(m.size as usize);
    (&mut f).take(m.size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != m.size || !ct_eq(&sha256(&bytes), &m.sha256) {
        log::warn!("update: downloaded file doesn't match the manifest's size or SHA-256");
        return Err(AppError::Invalid(tr!("The downloaded update didn't match its signed release information. It was deleted and nothing was installed.")));
    }
    super::identity::check(&bytes, &m.version)?;
    Ok(f)
}

/// The finished download checked, then renamed to `staged` (replacing an older one).
pub fn stage(partial: &Path, staged: &Path, m: &Manifest) -> Result<()> {
    match check_file(partial, m) {
        Ok(handle) => drop(handle),
        Err(e) => {
            let _ = std::fs::remove_file(partial);
            return Err(e);
        }
    }
    super::fsx::rename_replace(partial, staged)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    pub type Route = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

    /// A one-request-per-connection HTTP/1.1 server on 127.0.0.1 that records every request's
    /// path and headers. `slow` paths are sent in 16 KB pieces with a pause between.
    pub type Seen = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

    pub struct Server {
        pub port: u16,
        pub seen: Seen,
    }

    pub fn response(status: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len()).into_bytes();
        for (k, v) in headers {
            out.extend(format!("{k}: {v}\r\n").bytes());
        }
        out.extend(b"\r\n");
        out.extend(body);
        out
    }

    impl Server {
        pub fn start(route: Route, slow: bool) -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = seen.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    serve(stream, &route, &log, slow);
                }
            });
            Server { port, seen }
        }
    }

    fn serve(mut s: TcpStream, route: &Route, log: &Mutex<Vec<(String, HashMap<String, String>)>>, slow: bool) {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut first = String::new();
        if r.read_line(&mut first).is_err() {
            return;
        }
        let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
        let mut headers = HashMap::new();
        loop {
            let mut l = String::new();
            if r.read_line(&mut l).is_err() || l == "\r\n" || l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.trim_end().split_once(':') {
                headers.insert(k.to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        log.lock().unwrap().push((path.clone(), headers));
        let out = route(&path).unwrap_or_else(|| response("404 Not Found", &[], b""));
        if slow {
            for piece in out.chunks(16 * 1024) {
                if s.write_all(piece).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        } else {
            let _ = s.write_all(&out);
        }
    }

    fn local(port: u16) -> Endpoints {
        Endpoints { api: format!("http://127.0.0.1:{port}"), redirect_hosts: &["127.0.0.1", "localhost"], https_only: false }
    }

    const REPO: Repo = Repo { owner: "o", name: "r" };

    pub fn test_token() -> Token {
        Token::parse(&format!("github_pat_{}", "A".repeat(40))).unwrap()
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn tokens_are_validated_and_never_printed() {
        assert!(Token::parse("ghp_classic").is_err());
        assert!(Token::parse("github_pat_short").is_err());
        assert!(Token::parse(&format!("github_pat_{}!", "A".repeat(40))).is_err());
        let t = test_token();
        assert_eq!(format!("{t:?}"), "Token(<redacted>)");
        let dir = tempfile_dir("token");
        let p = dir.join("update-token.bin");
        assert!(load_token(&p).unwrap().is_none());
        save_token(&p, &t).unwrap();
        let raw = std::fs::read(&p).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"github_pat_"), "stored DPAPI-wrapped, not in plain text");
        assert_eq!(load_token(&p).unwrap().unwrap().0.as_str(), t.0.as_str());
        clear_token(&p).unwrap();
        assert!(load_token(&p).unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    pub fn tempfile_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("altharbor-test-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The token goes to the API host only; the redirect to the storage host carries none; a
    /// redirect outside the allowlist is refused.
    #[test]
    fn a_public_repository_is_read_without_credentials() {
        let api = Server::start(
            Box::new(|p| (p == "/repos/o/r/releases/latest").then(|| response("200 OK", &[], br#"{"assets":[{"id":1,"name":"a","size":1}]}"#))),
            false,
        );
        let ep = local(api.port);
        let http = client(&ep).unwrap();
        let assets = rt().block_on(latest(&http, &ep, REPO, None)).unwrap();
        assert_eq!(assets.len(), 1);
        let seen = api.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].1.contains_key("authorization"), "no Authorization header without a token");
    }

    #[test]
    fn the_token_never_follows_a_redirect_to_another_host() {
        let storage = Server::start(Box::new(|p| (p == "/blob/1").then(|| response("200 OK", &[], b"signature bytes"))), false);
        let sp = storage.port;
        let api = Server::start(
            Box::new(move |p| match p {
                "/repos/o/r/releases/latest" => Some(response("200 OK", &[], br#"{"assets":[{"id":1,"name":"altharbor-manifest.json.sig","size":15,"url":"http://evil.example/x"}]}"#)),
                "/repos/o/r/releases/assets/1" => Some(response("302 Found", &[("Location", format!("http://localhost:{sp}/blob/1"))], b"")),
                "/repos/o/r/releases/assets/2" => Some(response("302 Found", &[("Location", "http://evil.example/blob".into())], b"")),
                "/repos/o/r/releases/assets/3" => Some(response("401 Unauthorized", &[], b"")),
                _ => None,
            }),
            false,
        );
        let ep = local(api.port);
        let http = client(&ep).unwrap();
        let t = test_token();
        let rt = rt();
        let assets = rt.block_on(latest(&http, &ep, REPO, Some(&t))).unwrap();
        assert_eq!(assets, vec![Asset { id: 1, name: "altharbor-manifest.json.sig".into(), size: 15 }]);
        assert_eq!(rt.block_on(small_asset(&http, &ep, REPO, Some(&t), 1, 100)).unwrap(), b"signature bytes");
        let api_seen = api.seen.lock().unwrap().clone();
        assert!(api_seen.iter().all(|(_, h)| h.get("authorization").is_some_and(|a| a.starts_with("Bearer github_pat_"))), "API requests carry the token");
        let storage_seen = storage.seen.lock().unwrap().clone();
        assert_eq!(storage_seen.len(), 1, "the redirect was followed");
        assert!(!storage_seen[0].1.contains_key("authorization"), "no token on the storage host");
        assert!(rt.block_on(small_asset(&http, &ep, REPO, Some(&t), 2, 100)).is_err(), "redirect outside the allowlist");
        let e = rt.block_on(small_asset(&http, &ep, REPO, Some(&t), 3, 100)).unwrap_err().to_string();
        assert!(e.contains("refused the update token"), "{e}");
        let e = rt.block_on(small_asset(&http, &ep, REPO, Some(&t), 4, 100)).unwrap_err().to_string();
        assert!(e.contains("No AltHarbor release was found"), "{e}");
        assert!(rt.block_on(small_asset(&http, &ep, REPO, Some(&t), 1, 5)).is_err(), "over the size cap");
    }

    fn blob_server(body: Vec<u8>, slow: bool) -> Server {
        let body = Arc::new(body);
        Server::start(Box::new(move |p| (p == "/repos/o/r/releases/assets/7").then(|| response("200 OK", &[], &body))), slow)
    }

    #[test]
    fn download_reports_progress_and_stages_only_the_signed_file() {
        let dir = tempfile_dir("download");
        let exe = std::fs::read(format!("{}/../docs/research/fixtures/synthetic-pe-0.2.0.bin", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut m = Manifest {
            version: "0.2.0".into(),
            schema: 9,
            released: "2026-11-14".into(),
            notes: Default::default(),
            file_name: "altharbor-0.2.0-windows-x64.exe".into(),
            size: exe.len() as u64,
            sha256: sha256(&exe),
        };
        let srv = blob_server(exe.clone(), false);
        let ep = local(srv.port);
        let http = client(&ep).unwrap();
        let (partial, staged) = (dir.join("x.partial"), dir.join("x.exe"));
        let seen = Mutex::new(Vec::new());
        let never = AtomicBool::new(false);
        rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, m.size, &partial, &|d, t| seen.lock().unwrap().push((d, t)), &never)).unwrap();
        assert_eq!(seen.lock().unwrap().last(), Some(&(m.size, m.size)));
        stage(&partial, &staged, &m).unwrap();
        assert!(!partial.exists() && std::fs::read(&staged).unwrap() == exe);
        // While a checker holds the file, nothing can write to it.
        let held = check_file(&staged, &m).unwrap();
        assert!(OpenOptions::new().write(true).open(&staged).is_err(), "write-locked while checked");
        drop(held);

        // A different hash in the manifest: refused at staging, partial deleted.
        rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, m.size, &partial, &|_, _| {}, &never)).unwrap();
        m.sha256[0] ^= 1;
        assert!(stage(&partial, &dir.join("y.exe"), &m).is_err());
        assert!(!partial.exists() && !dir.join("y.exe").exists());
        m.sha256[0] ^= 1;
        // A signed size smaller than what the server sends: refused, nothing left.
        assert!(rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, m.size - 1, &partial, &|_, _| {}, &never)).is_err());
        assert!(!partial.exists());
        // Right hash and size but another version inside: refused by identity.
        let other = Manifest { version: "0.3.0".into(), ..m.clone() };
        rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, m.size, &partial, &|_, _| {}, &never)).unwrap();
        assert!(stage(&partial, &dir.join("z.exe"), &other).is_err());
        assert!(!partial.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_cancelled_download_leaves_nothing() {
        let dir = tempfile_dir("cancel");
        let body = vec![7u8; 1_000_000];
        let srv = blob_server(body, true);
        let ep = local(srv.port);
        let http = client(&ep).unwrap();
        let partial = dir.join("c.partial");
        let cancel = AtomicBool::new(false);
        let r = rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, 1_000_000, &partial, &|d, _| {
            if d > 100_000 {
                cancel.store(true, Ordering::SeqCst)
            }
        }, &cancel));
        assert!(matches!(r, Err(AppError::Cancelled)), "{r:?}");
        assert!(!partial.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Audit 2026-11-16: Cancel was only looked at between chunks, so a connection that went
    /// quiet ignored it (and kept every update step "busy") until the 30-minute timeout.
    #[test]
    fn audit_cancel_stops_a_stalled_download() {
        let dir = tempfile_dir("stall");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Promises 1 MB, sends 1 KB, then says nothing more while keeping the connection open.
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut l = String::new();
            while r.read_line(&mut l).is_ok_and(|n| n > 0) && l != "\r\n" {
                l.clear();
            }
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n");
            let _ = s.write_all(&[7u8; 1024]);
            std::thread::sleep(Duration::from_secs(30));
        });
        let ep = local(port);
        let http = client(&ep).unwrap();
        let partial = dir.join("s.partial");
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            c.store(true, Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        let r = rt().block_on(download(&http, &ep, REPO, Some(&test_token()), 7, 1_000_000, &partial, &|_, _| {}, &cancel));
        assert!(matches!(r, Err(AppError::Cancelled)), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "cancel took {:?}", started.elapsed());
        assert!(!partial.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
