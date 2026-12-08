use super::*;

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("roalt-datadir-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"x").unwrap();
}

fn json(data_dir: &Path, moved_from: Option<&Path>) -> String {
    serde_json::to_string(&Location { data_dir: data_dir.into(), moved_from: moved_from.map(Into::into) }).unwrap()
}

#[test]
fn location_json_picks_a_folder_with_a_database() {
    let tmp = temp_dir();
    let (default, moved, empty) = (tmp.join("default"), tmp.join("moved"), tmp.join("empty"));
    touch(&moved.join("roalt.db"));
    std::fs::create_dir_all(&empty).unwrap();
    let pick = |j: Option<&str>| chosen_dir(default.clone(), j).unwrap();

    assert_eq!(pick(None), (default.clone(), None));
    for bad in ["", "{", "[]", "null", r#"{"dataDir": 5}"#, r#"{"movedFrom": "C:\\x"}"#] {
        assert_eq!(pick(Some(bad)), (default.clone(), None), "{bad}");
    }
    assert_eq!(pick(Some(r#"{"dataDir": "relative\\moved"}"#)), (default.clone(), None));
    // Moved back to the default folder, which then lost its database: a fresh start there.
    assert_eq!(pick(Some(&json(&default, Some(&moved)))), (default.clone(), None));
    // A moved folder without a database (a drive not connected) is no fresh start.
    for gone in [empty.clone(), tmp.join("gone")] {
        let err = chosen_dir(default.clone(), Some(&json(&gone, Some(&default)))).unwrap_err();
        assert!(err.contains(&gone.display().to_string()) && err.contains(LOCATION), "{err}");
    }

    assert_eq!(pick(Some(&json(&moved, None))), (moved.clone(), None));
    assert_eq!(pick(Some(&json(&moved, Some(&default)))), (moved.clone(), Some(default.clone())));
    let extra = format!(r#"{{"dataDir": {}, "later": true}}"#, serde_json::to_string(&moved).unwrap());
    assert_eq!(pick(Some(&extra)), (moved.clone(), None));
    std::fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn move_targets() {
    let tmp = temp_dir();
    let current = tmp.join("Current");
    touch(&current.join("roalt.db"));
    let refused = |p: &Path| matches!(move_target(&current, &p.display().to_string()), Err(AppError::Invalid(_)));

    assert!(matches!(move_target(&current, r"relative\folder"), Err(AppError::Invalid(_))));
    assert!(matches!(move_target(&current, ""), Err(AppError::Invalid(_))));
    assert!(refused(&current));
    assert!(refused(&tmp.join("current")));
    assert!(refused(&tmp.join(r"current\.\")));
    assert!(refused(&current.join("sub")));
    assert!(refused(&tmp.join(r"other\..\CURRENT\sub")));
    for f in DB_FILES {
        let taken = tmp.join(format!("taken-{f}"));
        touch(&taken.join(f));
        assert!(refused(&taken), "{f}");
    }

    // A new folder, or an existing one without a database (other files are fine).
    let new = tmp.join(r"a\..\new");
    assert_eq!(move_target(&current, &format!("  {}  ", new.display())).unwrap(), tmp.join("new"));
    let existing = tmp.join("existing");
    touch(&existing.join("notes.txt"));
    assert_eq!(move_target(&current, &existing.display().to_string()).unwrap(), existing);
    // Beside the current folder, or above it.
    assert!(move_target(&current, &tmp.join("Current2").display().to_string()).is_ok());
    std::fs::remove_dir_all(&tmp).unwrap();
}

/// The logger, the Debug tab's history, the diagnostics report and `fatal` read and write one file
/// (the rebrand once renamed only the logger's, so the Debug tab showed nothing).
#[test]
fn one_log_file_for_the_logger_debug_tab_reports_and_fatal() {
    assert_eq!(log_file(Path::new(r"C:\d")), Path::new(r"C:\d\logs\altharbor.log"));
    let old = concat!("\"roalt", ".log\"");
    for (name, code) in [("main.rs", include_str!("main.rs")), ("commands.rs", crate::commands::SOURCE), ("diagnostics.rs", include_str!("diagnostics.rs"))] {
        assert!(!code.contains(old), "{name} still names the old log file");
    }
    let commands = crate::commands::SOURCE;
    assert_eq!(commands.matches("crate::log_file(&s.data_dir)").count(), 2, "debug_tail and the diagnostics report");
}

#[test]
fn a_finished_move_deletes_only_the_old_database() {
    let tmp = temp_dir();
    let (old, new) = (tmp.join("old"), tmp.join("new"));
    for f in DB_FILES.iter().chain(&["notes.txt", r"logs\altharbor.log", r"webview\x"]) {
        touch(&old.join(f));
        touch(&new.join(f));
    }
    let left = |dir: &Path| DB_FILES.iter().filter(|f| dir.join(f).exists()).count();

    // Never from the folder in use, however it is spelled.
    assert!(remove_old_db(&new, &tmp.join(r"NEW\.\")));
    assert_eq!(left(&new), DB_FILES.len());

    // Still open elsewhere (no delete sharing, like SQLite's): reported, so it is retried.
    use std::os::windows::fs::OpenOptionsExt;
    let held = std::fs::File::options().read(true).share_mode(1).open(old.join(DB_FILE)).unwrap();
    assert!(!remove_old_db(&new, &old));
    assert_eq!(left(&old), 1);
    drop(held);

    assert!(remove_old_db(&new, &old));
    assert_eq!(left(&old), 0);
    assert_eq!(left(&new), DB_FILES.len());
    assert!(old.join("notes.txt").exists() && old.join(r"logs\altharbor.log").exists() && old.join(r"webview\x").exists());
    // Already gone: nothing to do.
    assert!(remove_old_db(&new, &old));
    std::fs::remove_dir_all(&tmp).unwrap();
}
