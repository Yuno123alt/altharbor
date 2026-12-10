use super::*;
use crate::update::channel::tests::{Server, response, tempfile_dir, test_token};
use crate::update::crypto::{TestKey, sha256};
use crate::update::manifest::tests::{manifest_json, signed};
use std::sync::Mutex as StdMutex;

const TEST_REPO: Repo = Repo { owner: "o", name: "r" };

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

#[test]
fn quitting_installs_only_a_ready_update_with_automatic_install_on_and_nothing_running() {
    let ready = UpdateState::Ready { version: "0.1.1".into(), notes: Notes::default(), roblox_clients: 0, install_on_quit: true };
    let idle: Result<()> = Ok(());
    let busy: Result<()> = Err(AppError::Invalid("batch".into()));
    assert_eq!(quit_defer(&ready, true, false, false, 0, &idle), None);
    assert_eq!(quit_defer(&UpdateState::Available { version: "0.1.1".into(), notes: Notes::default(), size: 1 }, true, false, false, 0, &idle), Some("no downloaded update"));
    assert_eq!(quit_defer(&UpdateState::Downloading { version: "0.1.1".into(), done: 1, total: 2 }, true, false, false, 0, &idle), Some("no downloaded update"));
    assert_eq!(quit_defer(&ready, false, false, false, 0, &idle), Some("automatic installation is off"));
    assert_eq!(quit_defer(&ready, true, true, false, 0, &idle), Some("postponed"));
    assert_eq!(quit_defer(&ready, true, false, false, 2, &idle), Some("Roblox is running"));
    assert_eq!(quit_defer(&ready, true, false, true, 0, &idle), Some("this version rolled back before"));
    assert!(quit_defer(&ready, true, false, false, 0, &busy).is_some());
}

/// The first automatic check waits until the UI has painted, but never forever.
#[test]
fn discovery_first_check_waits_for_the_ui() {
    let flag = std::sync::Arc::new(AtomicBool::new(false));
    let notify = std::sync::Arc::new(tokio::sync::Notify::new());
    let (f, n) = (flag.clone(), notify.clone());
    let started = std::time::Instant::now();
    let ready = rt().block_on(async move {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            f.store(true, Ordering::SeqCst);
            n.notify_waiters();
        });
        wait_for_ui(&flag, &notify, Duration::from_secs(5)).await
    });
    assert!(ready && started.elapsed() >= Duration::from_millis(80), "waited for the signal");
    let never = AtomicBool::new(false);
    let started = std::time::Instant::now();
    assert!(!rt().block_on(wait_for_ui(&never, &tokio::sync::Notify::new(), Duration::from_millis(60))), "gave up at the limit");
    assert!(started.elapsed() >= Duration::from_millis(60));
    assert!(rt().block_on(wait_for_ui(&AtomicBool::new(true), &tokio::sync::Notify::new(), Duration::from_secs(5))), "already painted: no wait");
}

/// Background checks leave a download, a downloaded update and an install alone.
#[test]
fn discovery_background_checks_skip_busy_states() {
    let notes = Notes::default;
    for s in [
        UpdateState::Checking,
        UpdateState::Downloading { version: "0.1.1".into(), done: 1, total: 2 },
        UpdateState::Ready { version: "0.1.1".into(), notes: notes(), roblox_clients: 0, install_on_quit: false },
        UpdateState::Installing { version: "0.1.1".into() },
    ] {
        assert!(!background_should_check(&s), "{s:?}");
    }
    for s in [UpdateState::Idle, UpdateState::UpToDate, UpdateState::NoToken, UpdateState::Available { version: "0.1.1".into(), notes: notes(), size: 1 }, UpdateState::Failed { why: "x".into() }] {
        assert!(background_should_check(&s), "{s:?}");
    }
}

/// A check that finds the version already downloaded keeps it ready (no second download).
#[test]
fn discovery_a_check_keeps_a_downloaded_update_ready() {
    let ready = UpdateState::Ready { version: "0.1.1".into(), notes: Notes::default(), roblox_clients: 0, install_on_quit: false };
    assert!(keeps_ready(&ready, "0.1.1"));
    assert!(!keeps_ready(&ready, "0.1.2"), "a newer release replaces it");
    assert!(!keeps_ready(&UpdateState::Available { version: "0.1.1".into(), notes: Notes::default(), size: 1 }, "0.1.1"));
}

/// An offer on screen (available or ready) stays while its release is asked again: no
/// "checking" in between, which would close and reopen the update dialog.
#[test]
fn discovery_an_offer_on_screen_is_not_replaced_by_checking() {
    assert!(!announces_checking(&UpdateState::Available { version: "0.1.1".into(), notes: Notes::default(), size: 1 }));
    assert!(!announces_checking(&UpdateState::Ready { version: "0.1.1".into(), notes: Notes::default(), roblox_clients: 0, install_on_quit: false }));
    for s in [UpdateState::Idle, UpdateState::UpToDate, UpdateState::NoToken, UpdateState::Failed { why: "x".into() }] {
        assert!(announces_checking(&s), "{s:?}");
    }
}

fn local(port: u16) -> Endpoints {
    Endpoints { api: format!("http://127.0.0.1:{port}"), redirect_hosts: &["127.0.0.1", "localhost"], https_only: false }
}

fn test_trust<'a>(public: &'a [u8; 64]) -> Trust<'a> {
    Trust { public, key_id: "test-0000000000000000", channel: "stable", allow_test_key: true, current_version: "0.1.0", current_schema: 9 }
}

/// A private channel on a local server: release list, manifest, signature, exe.
fn channel_server(manifest: Vec<u8>, sig: Vec<u8>, exe: Vec<u8>, exe_name: &str) -> Server {
    let list = format!(
        r#"{{"assets":[{{"id":11,"name":"{MANIFEST_ASSET}","size":{}}},{{"id":12,"name":"{SIGNATURE_ASSET}","size":{}}},{{"id":13,"name":"{exe_name}","size":{}}}]}}"#,
        manifest.len(),
        sig.len(),
        exe.len()
    );
    Server::start(
        Box::new(move |p| match p {
            "/repos/o/r/releases/latest" => Some(response("200 OK", &[], list.as_bytes())),
            "/repos/o/r/releases/assets/11" => Some(response("200 OK", &[], &manifest)),
            "/repos/o/r/releases/assets/12" => Some(response("200 OK", &[], &sig)),
            "/repos/o/r/releases/assets/13" => Some(response("200 OK", &[], &exe)),
            _ => None,
        }),
        false,
    )
}

fn synthetic_exe() -> Vec<u8> {
    std::fs::read(format!("{}/../docs/research/fixtures/synthetic-pe-0.2.0.bin", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Check, download and stage end to end against a local private channel with a throwaway key.
#[test]
fn check_download_and_stage_a_signed_release() {
    let k = TestKey::new();
    let pk = k.public();
    let exe = synthetic_exe();
    let mut v = manifest_json("0.2.0", "test-0000000000000000", "test");
    v["file"]["size"] = exe.len().into();
    v["file"]["sha256"] = crypto::hex(&sha256(&exe)).into();
    let (mb, sb) = signed(&k, &v);
    let srv = channel_server(mb, sb, exe.clone(), "altharbor-0.2.0-windows-x64.exe");
    let ep = local(srv.port);
    let http = channel::client(&ep).unwrap();
    let found = rt().block_on(find(&http, &ep, TEST_REPO, &test_token(), &test_trust(&pk))).unwrap().unwrap();
    assert_eq!((found.manifest.version.as_str(), found.exe_asset), ("0.2.0", 13));
    assert!(!srv.seen.lock().unwrap().iter().any(|(p, _)| p.ends_with("/13")), "the check downloads no exe");
    let dir = tempfile_dir("e2e");
    let (partial, staged) = (dir.join("p"), dir.join("altharbor-0.2.0-windows-x64.exe"));
    let never = AtomicBool::new(false);
    rt().block_on(channel::download(&http, &ep, TEST_REPO, &test_token(), 13, found.manifest.size, &partial, &|_, _| {}, &never)).unwrap();
    channel::stage(&partial, &staged, &found.manifest).unwrap();
    assert_eq!(std::fs::read(&staged).unwrap(), exe);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nothing_newer_or_unsigned_or_mismatched_is_never_offered() {
    let k = TestKey::new();
    let pk = k.public();
    let exe = synthetic_exe();
    // Equal version: up to date.
    let (mb, sb) = signed(&k, &manifest_json("0.1.0", "test-0000000000000000", "test"));
    let srv = channel_server(mb, sb, exe.clone(), "altharbor-0.1.0-windows-x64.exe");
    let ep = local(srv.port);
    let http = channel::client(&ep).unwrap();
    assert_eq!(rt().block_on(find(&http, &ep, TEST_REPO, &test_token(), &test_trust(&pk))).unwrap(), None);
    // Signed by another key.
    let (mb, sb) = signed(&TestKey::new(), &manifest_json("0.2.0", "test-0000000000000000", "test"));
    let srv = channel_server(mb, sb, exe.clone(), "altharbor-0.2.0-windows-x64.exe");
    let ep = local(srv.port);
    assert!(rt().block_on(find(&http, &ep, TEST_REPO, &test_token(), &test_trust(&pk))).is_err());
    // The exe asset's size differs from the signed size.
    let (mb, sb) = signed(&k, &manifest_json("0.2.0", "test-0000000000000000", "test"));
    let srv = channel_server(mb, sb, exe, "altharbor-0.2.0-windows-x64.exe");
    let ep = local(srv.port);
    let e = rt().block_on(find(&http, &ep, TEST_REPO, &test_token(), &test_trust(&pk))).unwrap_err().to_string();
    assert!(e.contains("doesn't match its signed release information"), "{e}");
}

/// The upstream project's recorded release (installer assets, no manifest) is refused after reading only the list.
#[test]
fn an_upstream_release_is_never_downloaded() {
    let path = format!("{}/../docs/research/fixtures/github-releases-latest.json", env!("CARGO_MANIFEST_DIR"));
    let body = std::fs::read(path).unwrap();
    let srv = Server::start(Box::new(move |p| (p == "/repos/o/r/releases/latest").then(|| response("200 OK", &[], &body))), false);
    let ep = local(srv.port);
    let http = channel::client(&ep).unwrap();
    let pk = TestKey::new().public();
    let e = rt().block_on(find(&http, &ep, TEST_REPO, &test_token(), &test_trust(&pk))).unwrap_err().to_string();
    assert!(e.contains("no signed AltHarbor release information"), "{e}");
    let seen = srv.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "only the release list was read");
}

#[derive(Default)]
struct FakeIo {
    busy: bool,
    roblox: StdMutex<Vec<usize>>,
    steps: StdMutex<Vec<String>>,
    fail_watchdog: bool,
}

impl InstallIo for FakeIo {
    fn idle(&self) -> Result<()> {
        self.steps.lock().unwrap().push(format!("idle (hold {})", hold::active()));
        if self.busy { Err(AppError::Invalid("launch running".into())) } else { Ok(()) }
    }
    fn roblox_clients(&self) -> usize {
        let mut r = self.roblox.lock().unwrap();
        if r.len() > 1 { r.remove(0) } else { r.first().copied().unwrap_or(0) }
    }
    fn schema(&self) -> Result<i64> {
        Ok(9)
    }
    fn snapshot(&self, to: &Path) -> Result<()> {
        self.steps.lock().unwrap().push(format!("snapshot (hold {})", hold::active()));
        std::fs::write(to, b"snapshot").map_err(Into::into)
    }
    fn start_watchdog(&self, exe: &Path, _: &Path) -> Result<()> {
        self.steps.lock().unwrap().push(format!("watchdog {}", exe.file_name().unwrap().to_string_lossy()));
        if self.fail_watchdog { Err(AppError::Internal("spawn failed".into())) } else { Ok(()) }
    }
}

fn install_fixture(tag: &str) -> (PathBuf, Found, PathBuf, Places) {
    let dir = tempfile_dir(tag);
    let exe = synthetic_exe();
    let staged = dir.join("staged.exe");
    std::fs::write(&staged, &exe).unwrap();
    let installed = dir.join("altharbor.exe");
    std::fs::write(&installed, b"OLD EXE").unwrap();
    let updates = dir.join("updates");
    std::fs::create_dir_all(&updates).unwrap();
    let found = Found {
        exe_asset: 13,
        manifest: Manifest {
            version: "0.2.0".into(),
            schema: 9,
            released: "2026-11-14".into(),
            notes: Notes::default(),
            file_name: "altharbor-0.2.0-windows-x64.exe".into(),
            size: exe.len() as u64,
            sha256: sha256(&exe),
        },
    };
    let places = Places { exe: installed, updates, db: dir.join("roalt.db"), quiet: false };
    (dir, found, staged, places)
}

#[test]
fn install_waits_for_roblox_and_running_work_and_releases_the_hold() {
    let _g = hold::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, found, staged, places) = install_fixture("install-refusals");
    // Roblox running: refused before the hold, nothing written.
    let io = FakeIo { roblox: StdMutex::new(vec![2]), ..Default::default() };
    let e = begin_install(&found, &staged, &places, &io).unwrap_err();
    assert!(matches!(e, AppError::Wait(ref w) if w.contains("2 Roblox clients")), "{e:?}");
    assert!(io.steps.lock().unwrap().is_empty() && !hold::active());
    // A client started between the first look and the hold: seen by the re-check.
    let io = FakeIo { roblox: StdMutex::new(vec![0, 1]), ..Default::default() };
    assert!(matches!(begin_install(&found, &staged, &places, &io), Err(AppError::Wait(_))));
    assert!(!hold::active(), "hold released");
    // A launch, batch or unsaved signup: refused, with the hold already on when asked.
    let io = FakeIo { busy: true, ..Default::default() };
    assert!(begin_install(&found, &staged, &places, &io).is_err());
    assert_eq!(*io.steps.lock().unwrap(), vec!["idle (hold true)".to_string()]);
    assert!(!hold::active());
    // The staged file changed while waiting.
    std::fs::write(&staged, b"MZ swapped").unwrap();
    let io = FakeIo::default();
    assert!(begin_install(&found, &staged, &places, &io).is_err());
    assert!(!places.updates.join("journal.json").exists() && !hold::active());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn install_snapshots_under_the_hold_then_starts_the_watchdog() {
    let _g = hold::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, found, staged, places) = install_fixture("install-ok");
    let io = FakeIo::default();
    let j = begin_install(&found, &staged, &places, &io).unwrap();
    assert_eq!(j.phase, Phase::DbBackedUp);
    let steps = io.steps.lock().unwrap().clone();
    assert_eq!(steps, vec!["idle (hold true)".to_string(), "snapshot (hold true)".into(), format!("watchdog watchdog-{CURRENT}.exe")]);
    assert!(hold::active(), "the hold stays on: AltHarbor quits next");
    assert_eq!(std::fs::read(&j.watchdog_exe).unwrap(), b"OLD EXE", "the watchdog is the old version's copy");
    assert_eq!(std::fs::read(&places.exe).unwrap(), b"OLD EXE", "the old app never touches its own exe");
    assert_eq!(swap::load(&places.updates.join("journal.json")).unwrap().unwrap(), j);
    hold::end_installing();
    // A second install while that one is unfinished is refused.
    assert!(begin_install(&found, &staged, &places, &FakeIo::default()).is_err());
    assert!(!hold::active());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_watchdog_that_cannot_start_leaves_everything_as_it_was() {
    let _g = hold::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, found, staged, places) = install_fixture("install-nowatchdog");
    let io = FakeIo { fail_watchdog: true, ..Default::default() };
    assert!(begin_install(&found, &staged, &places, &io).is_err());
    assert!(!hold::active());
    let j = swap::load(&places.updates.join("journal.json")).unwrap().unwrap();
    assert_eq!(j.phase, Phase::RolledBack);
    assert_eq!(std::fs::read(&places.exe).unwrap(), b"OLD EXE");
    let _ = std::fs::remove_dir_all(dir);
}

/// Review finding: after a rollback the old version says why, with or without a channel.
#[test]
fn a_rolled_back_update_is_reported_whatever_the_channel() {
    let dir = tempfile_dir("state-after");
    let (jpath, mut j) = crate::update::swap::tests::setup(&dir);
    assert_eq!(state_after(&jpath, UpdateState::NotConfigured), UpdateState::NotConfigured, "no journal");
    j.phase = Phase::RolledBack;
    j.new_version = "9.9.9".into();
    j.outcome = Some("exited before it was healthy".into());
    std::fs::write(&jpath, serde_json::to_vec(&j).unwrap()).unwrap();
    let UpdateState::Failed { why } = state_after(&jpath, UpdateState::NotConfigured) else { panic!("not reported") };
    assert!(why.contains("9.9.9") && why.contains("exited before it was healthy"), "{why}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The production channel: the private releases repository and the release key (public half
/// only), test keys refused; its key id is the one derived from that public key.
#[test]
fn the_production_channel_is_the_private_repo_and_the_release_key() {
    let ch = CHANNEL.expect("a channel is configured");
    assert_eq!((ch.repo.owner, ch.repo.name, ch.name), ("Yuno123alt", "altharbor-releases", "stable"));
    assert!(!ch.allow_test_key);
    let public = public_key(ch).expect("128 hex digits");
    assert_eq!(ch.key_id, format!("ah-{}", &crypto::hex(&crypto::sha256(&public))[..16]));
    // A release signed by any test key (the Node tool's vector) is refused here.
    let path = format!("{}/../docs/research/fixtures/release-tool-manifest-vector.json", env!("CARGO_MANIFEST_DIR"));
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let bytes = crate::update::base64(v["manifest"].as_str().unwrap()).unwrap();
    assert!(manifest::verify(&bytes, v["sig"].as_str().unwrap().as_bytes(), &trust(ch, &public, 1)).is_err());
}

/// On request (`ALTHARBOR_VERIFY_RELEASE=<release folder>`, `--ignored`): the app's own verifier,
/// with the production channel, as an installed 0.1.0 at schema 15 would run it.
#[test]
#[ignore]
fn a_signed_release_folder_passes_the_production_channel() {
    let dir = std::path::PathBuf::from(std::env::var("ALTHARBOR_VERIFY_RELEASE").expect("ALTHARBOR_VERIFY_RELEASE"));
    let ch = CHANNEL.unwrap();
    let public = public_key(ch).unwrap();
    let t = Trust { current_version: "0.1.0", current_schema: 15, ..trust(ch, &public, 15) };
    let m = std::fs::read(dir.join(MANIFEST_ASSET)).unwrap();
    let s = std::fs::read(dir.join(SIGNATURE_ASSET)).unwrap();
    let Verified::Newer(found) = manifest::verify(&m, &s, &t).unwrap() else { panic!("not newer than 0.1.0") };
    let exe = std::fs::read(dir.join(&found.file_name)).unwrap();
    assert_eq!(crypto::sha256(&exe), found.sha256);
    assert_eq!(exe.len() as u64, found.size);
    crate::update::identity::check(&exe, &found.version).unwrap();
    println!("app verifier OK: {} {} {} bytes", found.version, found.file_name, found.size);
}

/// Every entry point still refuses first when there is no channel; the commands only delegate.
#[test]
fn without_a_channel_every_entry_refuses() {
    let src = include_str!("mod.rs");
    for f in ["pub async fn check(", "pub async fn download(", "pub async fn install(", "pub fn token_set(", "pub fn token_clear("] {
        let body = &src[src.find(f).unwrap_or_else(|| panic!("{f}"))..];
        let first = body.lines().nth(1).unwrap().trim();
        assert!(first.starts_with("let ch = configured(CHANNEL)?;") || first.starts_with("let _ch = configured(CHANNEL)?;") || first.starts_with("configured(CHANNEL)?;"), "{f} starts with {first}");
    }
    let spawn = &src[src.find("pub fn spawn(").unwrap()..];
    assert!(spawn[..spawn.find("loop {").unwrap()].contains("if CHANNEL.is_none()"));
    let commands = crate::commands::SOURCE;
    for (cmd, call) in [
        ("self_update_check", "crate::self_update::check(&app).await"),
        ("self_update_download", "crate::self_update::download(&app).await"),
        ("self_update_install", "crate::self_update::install(&app).await"),
        ("self_update_token_set", "crate::self_update::token_set(&token)"),
        ("self_update_token_clear", "crate::self_update::token_clear()"),
    ] {
        let body = &commands[commands.find(&format!("pub async fn {cmd}(")).or_else(|| commands.find(&format!("pub fn {cmd}("))).unwrap_or_else(|| panic!("{cmd}"))..];
        let body = &body[..body.find("\n}").unwrap()];
        assert_eq!(body.lines().count(), 2, "{cmd} only delegates");
        assert!(body.contains(call), "{cmd}");
    }
    let e = rt().block_on(async { configured(None).map(drop) }).unwrap_err().to_string();
    assert!(e.contains("Nothing was downloaded or run"));
}
