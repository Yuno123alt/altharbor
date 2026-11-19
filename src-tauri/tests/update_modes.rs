//! The real AltHarbor binary in its update modes, with a throwaway LOCALAPPDATA and data folder:
//! it must refuse quickly and never start the app (no database, no logs, no WebView profile).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("altharbor-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs the binary with `args` under `root` as LOCALAPPDATA and `root\data` as the data folder;
/// returns the exit code (killed and failed after 20 s).
fn run(root: &Path, args: &[&std::ffi::OsStr], stdin: &[u8]) -> i32 {
    use std::io::Write;
    let mut c = Command::new(env!("CARGO_BIN_EXE_altharbor"))
        .args(args)
        .env("LOCALAPPDATA", root)
        .env("ROALT_DATA_DIR", root.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut i = c.stdin.take().unwrap();
    let _ = i.write_all(stdin);
    drop(i);
    let start = Instant::now();
    loop {
        if let Some(st) = c.try_wait().unwrap() {
            return st.code().unwrap_or(-1);
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = c.kill();
            panic!("still running after 20 s: it started the app");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The data folder may hold the run's own `updates` folder (the watchdog's lock and log), but no
/// database, logs or WebView profile; nothing at all lands in LOCALAPPDATA.
fn nothing_started(root: &Path) {
    for started in ["roalt.db", "logs", "webview"] {
        assert!(!root.join("data").join(started).exists(), "no {started} in the data folder");
    }
    assert!(!root.join("AltHarbor").exists(), "nothing in LOCALAPPDATA's AltHarbor folder");
}

#[test]
fn watchdog_mode_refuses_bad_journals_without_starting_the_app() {
    let root = temp("watchdog");
    // A test run's updates folder is inside its data folder (ROALT_DATA_DIR), not LOCALAPPDATA's.
    let updates = root.join("data").join("updates");
    std::fs::create_dir_all(&updates).unwrap();
    let outside = root.join("journal.json");
    assert_eq!(run(&root, &["--update-watchdog".as_ref(), outside.as_os_str()], b""), 65);
    let installed = root.join("AltHarbor").join("updates").join("journal.json");
    assert_eq!(run(&root, &["--update-watchdog".as_ref(), installed.as_os_str()], b""), 65, "an installed copy's journal is outside a test run");
    std::fs::write(updates.join("journal.json"), b"{damaged").unwrap();
    assert_eq!(run(&root, &["--update-watchdog".as_ref(), updates.join("journal.json").as_os_str()], b""), 66);
    assert_eq!(std::fs::read(updates.join("journal.json")).unwrap(), b"{damaged", "left as it was");
    nothing_started(&root);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn probation_without_a_valid_session_exits_before_starting_the_app() {
    let root = temp("probation");
    let j = root.join("data").join("updates").join("journal.json");
    assert_eq!(run(&root, &["--update-probation".as_ref(), j.as_os_str()], b""), 70, "no session");
    assert_eq!(run(&root, &["--update-probation".as_ref(), j.as_os_str()], b"not a session\n"), 70, "malformed session");
    nothing_started(&root);
    let _ = std::fs::remove_dir_all(root);
}
