//! Settings, Discord webhooks, network status.

use super::*;

// ---------- discord ----------

/// Whether a webhook is set, and its id's last digits (never the URL). `Locked` while locked.
#[tauri::command]
pub fn discord_get(s: State<'_, App>) -> Result<DiscordStatus> {
    crate::discord::status(&s)
}

/// Stores a Discord webhook URL in the vault (only discord.com / discordapp.com webhooks);
/// None or "" removes it.
#[tauri::command]
pub fn discord_set(s: State<'_, App>, url: Option<String>) -> Result<DiscordStatus> {
    crate::discord::set(&s, url.as_deref())
}

/// Posts a test message to the webhook.
#[tauri::command]
pub async fn discord_test(s: State<'_, App>) -> Result<()> {
    crate::discord::test(&s).await
}

// ---------- settings ----------

#[tauri::command(async)]
pub fn settings_get(s: State<'_, App>) -> Result<Settings> {
    s.db.settings()
}

/// The current performance settings as a profile (JSON), for a file or a share code.
#[tauri::command]
pub fn performance_profile(s: State<'_, App>, preview_fps: Option<u32>) -> Result<String> {
    Ok(crate::performance::of(&s.db.settings()?, preview_fps, now_ms()))
}

#[tauri::command]
pub async fn performance_export(s: State<'_, App>, path: String, preview_fps: Option<u32>) -> Result<()> {
    let text = crate::performance::of(&s.db.settings()?, preview_fps, now_ms());
    crate::vault::backup::write_atomic(Path::new(&path), text.as_bytes())
}

/// The profile in the file at `path`, checked; nothing is saved (the UI shows it, then saves it
/// through `settings_set`).
#[tauri::command]
pub async fn performance_read(s: State<'_, App>, path: String) -> Result<crate::performance::Profile> {
    let refused = || AppError::Invalid(tr!("This isn't a AltHarbor performance profile."));
    if std::fs::metadata(&path)?.len() > crate::performance::MAX_BYTES as u64 {
        return Err(refused());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| refused())?;
    crate::performance::parse(&text, &s.db.settings()?)
}

/// As `performance_read`, for a profile's text (a pasted share code, decoded by the UI).
#[tauri::command]
pub fn performance_parse(s: State<'_, App>, text: String) -> Result<crate::performance::Profile> {
    crate::performance::parse(&text, &s.db.settings()?)
}

/// One benchmark at a time: each holds a blocking thread for about 22 s.
static BENCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Rounds after the warm-up, and the time between them: over the metrics' 1.9 s cache.
const BENCH_ROUNDS: usize = 8;
const BENCH_GAP: Duration = Duration::from_millis(2500);

/// Watches the clients in a game for about 22 s (nothing is launched or saved) and says what this
/// PC could turn on for `target` clients like them (default: as many as are in a game).
#[tauri::command]
pub async fn performance_benchmark(app: AppHandle, target: Option<u32>) -> Result<crate::performance::Benchmark> {
    use std::sync::atomic::Ordering;
    if BENCHING.swap(true, Ordering::SeqCst) {
        return Err(AppError::Invalid(tr!("A measurement is already running.")));
    }
    let r = blocking(move || benchmark(&app.state::<App>(), target)).await;
    BENCHING.store(false, Ordering::SeqCst);
    r?
}

fn benchmark(s: &App, target: Option<u32>) -> Result<crate::performance::Benchmark> {
    use crate::performance::{Bench, Benchmark, Caps, LONG_RUN_MS, Round, measured, suggest};
    let no_game = || AppError::Invalid(tr!("Start a client and let it reach a game first."));
    let in_game = || s.tracker.list().into_iter().filter(|i| i.state == InstanceState::InGame).collect::<Vec<_>>();
    if in_game().is_empty() {
        return Err(no_game());
    }
    let full_quality = s.db.full_quality_accounts()?;
    let mut rounds = Vec::new();
    // Round 0 warms up: the first CPU and GPU readings are None, and the GPU counters open slowly once.
    for i in 0..=BENCH_ROUNDS {
        if i > 0 {
            std::thread::sleep(BENCH_GAP);
        }
        let games = in_game();
        let free = s.tracker.free(&full_quality, now_ms());
        let front = crate::instances::process::foreground_pid();
        let all = s.metrics.sample(&s.tracker.clients());
        let system = s.metrics.system();
        let Some(system) = system.filter(|_| i > 0) else { continue };
        rounds.push(Round {
            games: all
                .iter()
                .filter(|m| games.iter().any(|g| g.id == m.instance_id))
                .map(|m| (m.clone(), front != Some(m.pid) && !free.contains(&m.instance_id)))
                .collect(),
            clients_mb: all.iter().map(|m| m.memory_mb).sum(),
            clients_cpu: all.iter().filter_map(|m| m.cpu_pct).sum(),
            system,
        });
    }
    rounds.retain(|r| !r.games.is_empty());
    let last = rounds.last().ok_or_else(no_game)?;
    let list = in_game();
    let cap_of = |id: &str| list.iter().find(|i| i.id == id).and_then(|i| i.applied_limits.cpu_cap);
    // No refusal only means none was tried, unless some client holds a cap.
    let caps = if !s.limiter.uncapped().is_empty() {
        Caps::Refused
    } else if list.iter().any(|i| i.applied_limits.cpu_cap.is_some()) {
        Caps::Works
    } else {
        Caps::Unknown
    };
    let week = now_ms() - 7 * 24 * 3_600_000;
    let crashes: Vec<Crash> = s.db.crashes()?.into_iter().filter(|c| c.at >= week).collect();
    let bench = Bench {
        under_limits: last.games.iter().any(|(m, bg)| *bg && cap_of(&m.instance_id).is_some()),
        caps,
        mem_restarts: crashes.iter().filter(|c| c.kind == CrashKind::Mem).count() as u32,
        long_crashes: crashes.iter().filter(|c| matches!(c.kind, CrashKind::Crash | CrashKind::Hang) && c.uptime_ms >= LONG_RUN_MS).count() as u32,
        ..measured(&rounds, cores())
    };
    // `suggest` keeps only suggestions that pass `performance::check`.
    let advice = suggest(&bench, &s.db.settings()?, target);
    Ok(Benchmark { bench, advice })
}

/// The performance part of a settings change, checked and applied to `v` (no side effects): also
/// what a performance profile is checked with (`performance::parse`).
pub(crate) fn apply_performance(v: &mut Settings, patch: &SettingsPatch) -> Result<()> {
    if let Some(f) = patch.fps_cap {
        check_fps(f)?;
        v.fps_cap = f;
    }
    if let Some(l) = patch.low_graphics { v.low_graphics = l }
    if let Some(l) = patch.lighter_rendering { v.lighter_rendering = l }
    if let Some(r) = patch.render_flags { v.render_flags = r }
    if let Some(m) = patch.minimize_on_launch { v.minimize_on_launch = m }
    if let Some(t) = patch.tiny_on_launch { v.tiny_on_launch = t }
    if patch.micro_width.is_some() || patch.micro_height.is_some() {
        let size = (patch.micro_width.unwrap_or(v.micro_width), patch.micro_height.unwrap_or(v.micro_height));
        check_window_size(size)?;
        (v.micro_width, v.micro_height) = size;
    }
    if let Some(m) = patch.mem_restart_mb {
        if m != 0 && !(512..=65_536).contains(&m) {
            return Err(AppError::Invalid(tr!("The memory limit must be 0 (off) or 512 to 65 536 MB.")));
        }
        v.mem_restart_mb = m;
    }
    if let Some(t) = patch.mem_throttle {
        if t.mb != 0 && !(512..=65_536).contains(&t.mb) {
            return Err(AppError::Invalid(tr!("The memory throttle must be 0 (off) or 512 to 65 536 MB.")));
        }
        if !(1..=100).contains(&t.cpu_cap) {
            return Err(AppError::Invalid(tr!("The throttle's CPU limit must be 1 to 100 %.")));
        }
        v.mem_throttle = t;
    }
    if let Some(m) = patch.trim_every_min {
        if m > 24 * 60 {
            return Err(AppError::Invalid(tr!("Trimming can be at most once a day apart.")));
        }
        v.trim_every_min = m;
    }
    if let Some(a) = patch.auto_spread { v.auto_spread = a }
    if let Some(f) = patch.fair_cap { v.fair_cap = f }
    if let Some(a) = patch.adaptive {
        check_limits(&a.background)?;
        v.adaptive = a;
    }
    Ok(())
}

#[tauri::command]
pub fn settings_set(app: AppHandle, s: State<'_, App>, patch: SettingsPatch) -> Result<Settings> {
    if patch.auto_lock_minutes.is_some() {
        unlocked(&s)?;
    }
    let afk_changed = patch.anti_afk.is_some();
    let mut v = s.db.settings()?;
    apply_performance(&mut v, &patch)?;
    if let Some(t) = patch.theme { v.theme = t }
    if let Some(l) = &patch.language {
        if !(l.is_empty() || crate::i18n::LANGS.contains(&l.as_str())) {
            return Err(AppError::Invalid(tr!("That language isn't available.")));
        }
        v.language = l.clone();
    }
    if let Some(a) = patch.accent {
        if !(a.is_empty() || (a.len() == 7 && a.starts_with('#') && a[1..].bytes().all(|c| c.is_ascii_hexdigit()))) {
            return Err(AppError::Invalid(tr!("The accent must be a #rrggbb colour.")));
        }
        v.accent = a.to_ascii_lowercase();
    }
    if let Some(d) = patch.background_dim {
        if d > 95 {
            return Err(AppError::Invalid(tr!("The background dim must be 0 to 95 %.")));
        }
        v.background_dim = d;
    }
    if let Some(d) = patch.density { v.density = d }
    if let Some(m) = patch.auto_lock_minutes {
        if m > 24 * 60 {
            return Err(AppError::Invalid(tr!("Auto-lock can be at most 24 hours.")));
        }
        v.auto_lock_minutes = m;
    }
    if let Some(c) = patch.clipboard_clear_seconds {
        if !(5..=300).contains(&c) {
            return Err(AppError::Invalid(tr!("Clipboard clearing must be between 5 and 300 seconds.")));
        }
        v.clipboard_clear_seconds = c;
    }
    if let Some(c) = patch.cache_minutes {
        if !(1..=24 * 60).contains(&c) {
            return Err(AppError::Invalid(tr!("Cache time must be between 1 minute and 24 hours.")));
        }
        v.cache_minutes = c;
    }
    if let Some(r) = patch.auto_rejoin { v.auto_rejoin = r }
    if let Some(r) = patch.auto_restart_on_crash { v.auto_restart_on_crash = r }
    if let Some(n) = patch.breaker_max {
        if !(1..=20).contains(&n) {
            return Err(AppError::Invalid(tr!("The restart limit must be between 1 and 20.")));
        }
        v.breaker_max = n;
    }
    if let Some(m) = patch.breaker_window_min {
        if !(1..=240).contains(&m) {
            return Err(AppError::Invalid(tr!("The restart window must be between 1 minute and 4 hours.")));
        }
        v.breaker_window_min = m;
    }
    if let Some(g) = patch.close_grace_s {
        if !(1..=60).contains(&g) {
            return Err(AppError::Invalid(tr!("The close grace must be between 1 and 60 seconds.")));
        }
        v.close_grace_s = g;
    }
    if let Some(a) = patch.launch_args {
        crate::launcher::launch_args(&a)?;
        v.launch_args = a.trim().to_owned();
    }
    if let Some(f) = patch.custom_flags {
        crate::launcher::flags::check(&f)?;
        v.custom_flags = f;
    }
    if let Some(c) = patch.custom_flags_scope { v.custom_flags_scope = c }
    if let Some(l) = patch.lock_purchases { v.lock_purchases = l }
    if let Some(l) = patch.tab_layout { v.tab_layout = l }
    if let Some(x) = patch.style { v.style = x }
    if let Some(d) = patch.decorations { v.decorations = d }
    if let Some(c) = patch.close_to_tray { v.close_to_tray = c }
    if let Some(s) = patch.skip_splash { v.skip_splash = s }
    if let Some(p) = patch.protect_main { v.protect_main = p }
    if let Some(h) = patch.hide_usernames { v.hide_usernames = h }
    if let Some(m) = patch.startup_delay_min { v.startup_delay_min = m.min(30) }
    if let Some(h) = patch.health_scan_hours { v.health_scan_hours = h.min(168) }
    if let Some(m) = patch.mute_on_launch { v.mute_on_launch = m }
    if let Some(k) = patch.keep_awake { v.keep_awake = k }
    if let Some(l) = patch.window_layout { v.window_layout = l }
    if let Some(a) = patch.anti_afk {
        // Roblox disconnects after 20 idle minutes.
        crate::instances::afk::check_interval(a.interval_min).map_err(AppError::Invalid)?;
        // The account switches belong to `afk_set_account`: a patch from a stale cached copy (the
        // Settings row sends the whole object) must not switch accounts back on or off.
        v.anti_afk = crate::model::AntiAfk { user_ids: std::mem::take(&mut v.anti_afk.user_ids), ..a };
    }
    if let Some(mut d) = patch.discord {
        if d.status_every_min != 0 && !(5..=24 * 60).contains(&d.status_every_min) {
            return Err(AppError::Invalid(tr!("The status summary must be off (0) or every 5 minutes to 24 hours.")));
        }
        d.ping = crate::discord::parse_ping(&d.ping)?;
        v.discord = d;
    }
    if let Some(a) = patch.auto_update { v.auto_update = a }
    let self_update = patch.self_update.filter(|&u| u != v.self_update);
    if let Some(u) = self_update { v.self_update = u }
    let auto_install = patch.auto_install.filter(|&a| a != v.auto_install);
    if let Some(a) = auto_install { v.auto_install = a }
    if let Some(p) = patch.discord_presence { v.discord_presence = p }
    if let Some(o) = patch.online_count { v.online_count = o }
    if let Some(r) = patch.rolimons_values { v.rolimons_values = r }
    if let Some(c) = patch.clean_logs { v.clean_logs = c }
    if let Some(d) = patch.launch_delay_ms {
        if !(2_000..=60_000).contains(&d) {
            return Err(AppError::Invalid(tr!("The launch delay must be between 2 and 60 seconds.")));
        }
        v.launch_delay_ms = d;
    }
    // Multi-instance itself goes through multi_instance_set (it has to take or drop the lock).
    if let Some(p) = patch.protect_shared_login
        && p != v.protect_shared_login
    {
        v.protect_shared_login = p;
        if !p {
            s.multi.release_shared();
        } else if v.multi_instance {
            protect_running(&s, &v);
        }
    }
    // Last: it takes effect at once, so only once everything else is valid; put back if the
    // save then fails, so Windows and the settings agree.
    let had = v.panic_hotkey.clone();
    if let Some(k) = patch.panic_hotkey {
        let k = k.trim();
        set_panic_hotkey(&app, &had, k)?;
        v.panic_hotkey = k.to_owned();
    }
    let rest = {
        if let Some(a) = patch.allow_public_networks {
            v.allow_public_networks = a;
        }
        s.db.save_settings(&v)
    };
    if rest.is_err()
        && v.panic_hotkey != had
        && let Err(e) = set_panic_hotkey(&app, &v.panic_hotkey, &had)
    {
        log::warn!("could not roll back the panic hotkey after a failed save: {e}");
    }
    rest?;
    // AFK plans afresh, once, with the new interval, action or accounts (no second schedule).
    if afk_changed {
        s.afk.changed();
        crate::instances::afk::publish(&app);
    }
    // Once saved: a refused change never loosens the lock Browse is under.
    crate::browse::set_lock(v.lock_purchases);
    s.awake.set_enabled(v.keep_awake);
    if patch.language.is_some() {
        crate::i18n::set(&v.language);
        crate::tray::refresh(&app);
    }
    if let Some(u) = self_update {
        crate::self_update::switched(&app, u);
    }
    if auto_install.is_some() {
        crate::self_update::auto_switched(&app);
    }
    Ok(v)
}

// ---------- network ----------

/// Whether a Public network is connected (`network`); app://network sends changes.
#[tauri::command]
pub fn network_status(s: State<'_, App>) -> NetworkStatus {
    s.network.get()
}
