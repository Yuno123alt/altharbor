//! Settings and the options inside them.

use super::*;

/// Where launched clients' windows go (`instances::window::slot_rect`) once they reach a game.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum WindowLayout {
    /// Where Roblox puts them (and "Tiny on launch", if on).
    #[default]
    Off,
    /// A grid as big as all of them fit, like the Dashboard's Tile.
    Fit,
    /// Tiny-sized cells, as many as fit, left to right.
    Tiny,
}

/// Where the accounts go in the window.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum TabLayout {
    /// Accounts as tabs on Home, sections on the left.
    #[default]
    Top,
    /// Accounts listed on the left, sections as tabs along the top.
    Side,
}

#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Theme {
    /// `neon` and `bricks` were dark palettes in 0.5.0; their colours are now an accent.
    #[default]
    #[serde(alias = "neon", alias = "bricks")]
    Dark,
    #[serde(alias = "sakura")]
    Light,
    System,
}

/// Harbor's look, or its Christmas variant (dark appearance only; chosen by the user, never by date).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Style {
    #[default]
    Harbor,
    Christmas,
}


#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Density {
    #[default]
    Detailed,
    Compact,
}

/// App settings, stored as one JSON value. New fields need `#[serde(default)]` semantics,
/// which the struct-level default gives.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Settings {
    pub theme: Theme,
    pub style: Style,
    /// Christmas's garland, holly and winter details; off keeps only its colours.
    pub decorations: bool,
    pub tab_layout: TabLayout,
    /// `#rrggbb`, or "" for the theme's own lime.
    pub accent: String,
    /// How much of the theme's background covers a custom background image, 0-95 %.
    pub background_dim: u8,
    pub density: Density,
    /// Master-password mode only.
    pub auto_lock_minutes: u32,
    pub clipboard_clear_seconds: u32,
    /// How long account info is reused before Roblox is asked again.
    pub cache_minutes: u32,
    /// Hold Roblox's single-instance lock so several clients can run.
    pub multi_instance: bool,
    /// While multi-instance is on, lock Roblox's shared login files so clients can't
    /// overwrite each other's session (teleport error 773, wrong account shown).
    pub protect_shared_login: bool,
    /// Bulk launch: wait between two launches (±1 s jitter is added), 2 000..=60 000.
    pub launch_delay_ms: u32,
    /// Relaunch a client Roblox disconnects (kicked, server shut down, connection lost; not the
    /// player's own Leave or a sign-in elsewhere) into the same target, within the breaker.
    pub auto_rejoin: bool,
    /// Relaunch a client that ended without AltHarbor closing it or stopped responding (a window
    /// closed by hand looks the same, so it is opt-in), within the breaker.
    pub auto_restart_on_crash: bool,
    /// Crash breaker: at most this many rejoins and restarts of one account (1..=20) ...
    pub breaker_max: u32,
    /// ... within this many minutes (1..=240); then AltHarbor gives up on it.
    pub breaker_window_min: u32,
    /// How long a closed client gets to exit before it is terminated, 1..=60 s.
    pub close_grace_s: u32,
    /// Extra client arguments after the launch URI (`launcher::launch_args` rules); "" for none.
    pub launch_args: String,
    /// Closing the window hides it; the tray icon brings it back or quits.
    pub close_to_tray: bool,
    /// Open at full size, without the start-up animation (`splash`); from the next start.
    pub skip_splash: bool,
    /// Select-all (accounts list, launch picker) leaves the MAIN account out.
    pub protect_main: bool,
    /// Show Alt 1, Alt 2... instead of usernames and display names (for streaming and screenshots).
    pub hide_usernames: bool,
    /// Minutes after Windows starts during which AltHarbor makes no launch of its own (batches, rejoin,
    /// restart); 0: no delay. A launch you start yourself is never held.
    pub startup_delay_min: u32,
    /// Hours between automatic checks of every account's sign-in and ban; 0: only when you ask.
    pub health_scan_hours: u32,
    /// Each client's own Windows audio session is muted once it reaches a game (`instances::audio`).
    pub mute_on_launch: bool,
    /// Hold off automatic idle sleep while AltHarbor tracks a running client (`instances::awake`).
    pub keep_awake: bool,
    /// Launched clients go into this layout on AltHarbor's monitor; not Off: it replaces `tiny_on_launch`.
    pub window_layout: WindowLayout,
    /// Restart a client whose private memory stays over this many MB (3 samples, 10 s apart),
    /// within the breaker; 0: off, else 512..=65 536.
    pub mem_restart_mb: u32,
    /// Hold a client to a CPU cap (lowering its frame rate) while its private memory is over a limit.
    pub mem_throttle: MemThrottle,
    /// Trim each client's working set this often (minutes, 0: off) unless its own limits say.
    pub trim_every_min: u32,
    /// Give each client its own share of the CPU cores (round-robin) unless its limits say.
    pub auto_spread: bool,
    /// Divide the CPU among the clients: each gets a cap that shrinks as more run
    /// (`limits::fair_cap`), unless it has its own; separate from `adaptive`'s, which it tightens.
    pub fair_cap: bool,
    pub adaptive: Adaptive,
    /// Outbound limit for all Roblox clients together (a Windows QoS policy, set with admin
    /// rights by `bandwidth_apply`, which alone changes this); 0: none.
    pub bandwidth_kbps: u32,
    pub anti_afk: AntiAfk,
    /// Which events go to the Discord webhook (the webhook itself is in the vault).
    pub discord: DiscordEvents,
    /// Install a new Roblox version on its own once no client runs and no launch or batch does
    /// (never over a bootstrapper; the installer is signature-checked as always).
    pub auto_update: bool,
    /// Ask GitHub for a newer AltHarbor at start and every 6 hours (`self_update`); it is offered,
    /// never installed without a click unless `auto_install` is on too.
    pub self_update: bool,
    /// With `self_update` on: download and verify a newer AltHarbor in the background, then install
    /// it when you quit AltHarbor (never on close to the tray, never while Roblox or a launch runs).
    /// Off unless stored: a new profile stores it on, with `self_update` (`storage`); profiles from
    /// before it existed, and settings read back without it, never install by themselves.
    pub auto_install: bool,
    /// Discord rich presence through the Discord app on this PC (`rpc`): "Playing AltHarbor" with
    /// the game and how many alts run.
    pub discord_presence: bool,
    /// Ping AltHarbor's online counter every 2 minutes with a random id made once per launch, and
    /// show how many people use AltHarbor beside the Discord button (`online`). Off: nothing is sent.
    pub online_count: bool,
    /// While counting an account's limiteds, download Rolimons' public item list (`rolimons`;
    /// api.rolimons.com, at most every 30 minutes) and add its value, demand and trend. No user id,
    /// name or cookie is sent. Off by default: Rolimons isn't Roblox.
    pub rolimons_values: bool,
    /// Hide each client (without taking the focus) once, when it first reaches a game, unless its
    /// account is full quality. A hidden client (`instances::window`) stays live while Home shows
    /// it and sleeps otherwise, and comes back from the taskbar or Alt-Tab.
    pub minimize_on_launch: bool,
    /// System-wide key combination for Kill all, like "Ctrl+Shift+F12"; "" for none.
    pub panic_hotkey: String,
    /// Delete old or huge Roblox client logs at start and every hour (`logwatch::clean`).
    pub clean_logs: bool,
    /// FPS cap given to each client a launch starts (Roblox's own Maximum Frame Rate,
    /// `launcher::client_settings`), unless the account has its own; 0: leave Roblox alone, else 5..=360.
    pub fps_cap: u32,
    /// Start clients at Roblox's lowest graphics quality (`launcher::client_settings`).
    pub low_graphics: bool,
    /// Start clients with Roblox's allowed lightweight rendering flags (`launcher::flags`): low
    /// geometry detail and what `render_flags` picks.
    pub lighter_rendering: bool,
    pub render_flags: RenderFlags,
    /// The user's own FFlags (`launcher::flags`), written over `lighter_rendering`'s at each
    /// launch while `custom_flags_scope` is Global; Roblox ignores those off its allowlist.
    pub custom_flags: BTreeMap<String, String>,
    /// Whose FFlags a launch writes: `custom_flags`, or the account's own.
    pub custom_flags_scope: FlagScope,
    /// Browse refuses anything that spends Robux (free items still work) and the Robux, Premium and
    /// billing pages (`browse`); AltHarbor's own private server purchase is refused too. On by default.
    pub lock_purchases: bool,
    /// Width and height "Make it tiny" and "Tile tiny windows" use.
    pub micro_width: u32,
    pub micro_height: u32,
    /// Each new client goes tiny as soon as it has a window, unless its account is Full quality.
    pub tiny_on_launch: bool,
    /// Launch on a Public network too (`network`); off: refused. On by default.
    pub allow_public_networks: bool,
    /// UI and message language (`i18n::LANGS`), or "" to follow Windows' display language.
    pub language: String,
}

/// The network AltHarbor runs on (`network`). Never its name: streamers show AltHarbor on screen.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkStatus {
    /// A connected Public network with internet access.
    pub public: bool,
}

/// The memory throttle: a client whose private memory is over `mb` at a 10 s sample gets at
/// most `cpu_cap` percent of the CPU (its frame rate drops with it) until it is back under 90 %
/// of `mb`. Tightens a client's own cap, never loosens it; the window in front too.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MemThrottle {
    /// 0: off, else 512..=65 536.
    pub mb: u32,
    /// 1..=100.
    pub cpu_cap: u8,
}

impl Default for MemThrottle {
    fn default() -> Self {
        Self { mb: 0, cpu_cap: 10 }
    }
}

/// Anti-aliasing samples; `Default` leaves it to Roblox.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Msaa {
    Default,
    #[default]
    X1,
    X2,
    X4,
}

/// Roblox's texture detail tiers; `Default` leaves it to Roblox.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TextureQuality {
    Default,
    #[default]
    Lowest,
    Low,
    Medium,
    High,
}

/// The graphics backend to ask for. Roblox can ignore it: client 0.745 stayed on Direct3D 11 when
/// asked for Vulkan or OpenGL.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RenderMode {
    #[default]
    Default,
    D3d11,
    Vulkan,
    Opengl,
}

/// What `lighter_rendering` writes (`launcher::flags`). The default is what it has always done.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct RenderFlags {
    pub msaa: Msaa,
    pub texture: TextureQuality,
    pub mode: RenderMode,
    pub gray_sky: bool,
    pub no_grass: bool,
    pub lowest_frm: bool,
    pub pause_voxelizer: bool,
}

impl Default for RenderFlags {
    fn default() -> Self {
        Self { msaa: Msaa::X1, texture: TextureQuality::Lowest, mode: RenderMode::Default, gray_sky: false, no_grass: true, lowest_frm: true, pause_voxelizer: false }
    }
}

/// Where custom FFlags come from (`Settings.custom_flags_scope`).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum FlagScope {
    /// `Settings.custom_flags`, for every account.
    #[default]
    Global,
    /// Each account's own `custom_flags`.
    Account,
}

/// Anti-AFK: every `interval_min` (1..=19) minutes each client in a game that hasn't opted out
/// gets a key press (`instances::afk`).
///
/// Only preferences are stored: whether AFK runs is the session's own state (`instances::afk::Control`),
/// so a restart never resumes input by itself. An old stored `enabled` is ignored.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AntiAfk {
    /// 1..=19 (Roblox disconnects after 20 idle minutes); 15 by default.
    pub interval_min: u32,
    pub action: AfkAction,
    /// The Roblox user ids of the accounts switched on ("Use AFK"). User ids, not account ids:
    /// account ids are reused once an account is removed.
    pub user_ids: Vec<i64>,
}

impl Default for AntiAfk {
    fn default() -> Self {
        Self { interval_min: 15, action: AfkAction::F13, user_ids: Vec::new() }
    }
}

/// What AFK sends to a client.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AfkAction {
    /// F13 pressed and released by scan code (no game binds it).
    #[default]
    F13,
    /// One mouse-wheel step in, then one out, over the client.
    Zoom,
}

/// One account's AFK state, as the AFK page shows it.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AfkState {
    /// "Use AFK" is off for it.
    Off,
    /// On, but AFK isn't running (or it has no client in a game).
    Ready,
    /// Its next action is planned.
    Scheduled,
    /// Due, but the keyboard or mouse is in use: it waits.
    WaitingForYou,
    /// Input is being sent to it now.
    SendingInput,
    /// Its last attempt didn't go through (`detail` says why).
    Failed,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AfkAccount {
    pub account_id: i64,
    pub on: bool,
    pub state: AfkState,
    /// Why it failed or waits; None otherwise.
    pub detail: Option<String>,
}

/// One action's result (recent results, newest first).
#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AfkResult {
    /// Unix ms.
    pub at_ms: i64,
    pub account_id: i64,
    pub ok: bool,
    pub note: String,
}

/// Keep PC awake as it is now (`instances::awake`); `keep_awake_status` and `keep-awake://status` carry it.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum KeepAwakeState {
    /// The setting is off (or AltHarbor is quitting).
    Off,
    /// On, but no running client is tracked: no request.
    Waiting,
    /// Windows accepted the request: automatic idle sleep is held off.
    Active,
    /// On and wanted, but Windows refused the request or the helper couldn't start (`reason`).
    Unavailable,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct KeepAwakeStatus {
    pub state: KeepAwakeState,
    /// Running clients counted (`Tracker::awake_clients`).
    pub clients: u32,
    /// Why it is unavailable, in the UI's language.
    pub reason: Option<String>,
}

/// What `afk_status` and `afk://status` carry.
#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AfkStatus {
    pub running: bool,
    pub action: AfkAction,
    pub interval_min: u32,
    /// Unix ms of the next planned action while running (computed from the monotonic schedule when
    /// sent; the page counts down from it); None when stopped or nothing is planned.
    pub next_at_ms: Option<i64>,
    pub accounts: Vec<AfkAccount>,
    pub recent: Vec<AfkResult>,
}


/// Events sent to the Discord webhook (`discord`), each on or off.
#[derive(Serialize, Deserialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct DiscordEvents {
    pub crash: bool,
    pub hang: bool,
    pub mem_restart: bool,
    pub disconnect: bool,
    /// Auto-rejoins and auto-restarts that went ahead.
    pub restart: bool,
    /// The crash breaker gave up on an account.
    pub breaker: bool,
    pub batch_done: bool,
    /// A client first got into a game (not after a rejoin, restart or reconnect).
    pub launch: bool,
    /// A summary of the running clients every this many minutes (0: off, else 5..=1440).
    pub status_every_min: u32,
    /// Who bad alerts mention, as `<@id>` (a user) or `<@&id>` (a role); "" for no one.
    pub ping: String,
}

impl Default for DiscordEvents {
    fn default() -> Self {
        Self { crash: true, hang: true, mem_restart: true, disconnect: true, restart: true, breaker: true, batch_done: true, launch: false, status_every_min: 0, ping: String::new() }
    }
}

/// The Discord webhook as the UI may see it: never the URL or its token.
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DiscordStatus {
    pub configured: bool,
    /// The webhook id's last 4 digits, e.g. "…4821".
    pub webhook: Option<String>,
}

/// The adaptive resource manager: clients whose window isn't in front get `background`;
/// a client with its own limits keeps them.
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Adaptive {
    pub enabled: bool,
    pub background: Limits,
}

impl Default for Adaptive {
    fn default() -> Self {
        Self { enabled: false, background: Limits { cpu_cap: Some(25), eco: true, ..Limits::default() } }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            style: Style::Harbor,
            decorations: true,
            tab_layout: TabLayout::Top,
            accent: String::new(),
            background_dim: 60,
            density: Density::Detailed,
            auto_lock_minutes: 15,
            clipboard_clear_seconds: 30,
            cache_minutes: 10,
            multi_instance: true,
            protect_shared_login: true,
            launch_delay_ms: 6_000,
            auto_rejoin: false,
            auto_restart_on_crash: false,
            breaker_max: 3,
            breaker_window_min: 10,
            close_grace_s: 5,
            launch_args: String::new(),
            close_to_tray: false,
            skip_splash: false,
            protect_main: true,
            hide_usernames: false,
            startup_delay_min: 0,
            health_scan_hours: 0,
            mute_on_launch: false,
            keep_awake: false,
            window_layout: WindowLayout::Off,
            mem_restart_mb: 0,
            mem_throttle: MemThrottle::default(),
            trim_every_min: 0,
            auto_spread: false,
            fair_cap: false,
            adaptive: Adaptive::default(),
            bandwidth_kbps: 0,
            anti_afk: AntiAfk::default(),
            discord: DiscordEvents::default(),
            auto_update: false,
            self_update: false,
            auto_install: false,
            discord_presence: false,
            online_count: false,
            rolimons_values: false,
            minimize_on_launch: false,
panic_hotkey: String::new(),
            clean_logs: false,
            fps_cap: 0,
            low_graphics: true,
            lighter_rendering: true,
            render_flags: RenderFlags::default(),
            custom_flags: BTreeMap::new(),
            custom_flags_scope: FlagScope::Global,
            lock_purchases: true,
            micro_width: 320,
            micro_height: 240,
            tiny_on_launch: false,
            allow_public_networks: true,
            language: String::new(),
        }
    }
}

#[derive(Deserialize, TS, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SettingsPatch {
    #[ts(optional)]
    pub theme: Option<Theme>,
    #[ts(optional)]
    pub style: Option<Style>,
    #[ts(optional)]
    pub decorations: Option<bool>,
    #[ts(optional)]
    pub tab_layout: Option<TabLayout>,
    #[ts(optional)]
    pub accent: Option<String>,
    #[ts(optional)]
    pub background_dim: Option<u8>,
    #[ts(optional)]
    pub density: Option<Density>,
    #[ts(optional)]
    pub auto_lock_minutes: Option<u32>,
    #[ts(optional)]
    pub clipboard_clear_seconds: Option<u32>,
    #[ts(optional)]
    pub cache_minutes: Option<u32>,
    #[ts(optional)]
    pub protect_shared_login: Option<bool>,
    #[ts(optional)]
    pub launch_delay_ms: Option<u32>,
    #[ts(optional)]
    pub auto_rejoin: Option<bool>,
    #[ts(optional)]
    pub auto_restart_on_crash: Option<bool>,
    #[ts(optional)]
    pub breaker_max: Option<u32>,
    #[ts(optional)]
    pub breaker_window_min: Option<u32>,
    #[ts(optional)]
    pub close_grace_s: Option<u32>,
    #[ts(optional)]
    pub launch_args: Option<String>,
    #[ts(optional)]
    pub close_to_tray: Option<bool>,
    #[ts(optional)]
    pub skip_splash: Option<bool>,
    #[ts(optional)]
    pub protect_main: Option<bool>,
    #[ts(optional)]
    pub hide_usernames: Option<bool>,
    #[ts(optional)]
    pub startup_delay_min: Option<u32>,
    #[ts(optional)]
    pub health_scan_hours: Option<u32>,
    #[ts(optional)]
    pub mute_on_launch: Option<bool>,
    #[ts(optional)]
    pub keep_awake: Option<bool>,
    #[ts(optional)]
    pub window_layout: Option<WindowLayout>,
    #[ts(optional)]
    pub mem_restart_mb: Option<u32>,
    #[ts(optional)]
    pub mem_throttle: Option<MemThrottle>,
    #[ts(optional)]
    pub trim_every_min: Option<u32>,
    #[ts(optional)]
    pub auto_spread: Option<bool>,
    #[ts(optional)]
    pub fair_cap: Option<bool>,
    #[ts(optional)]
    pub adaptive: Option<Adaptive>,
    #[ts(optional)]
    pub anti_afk: Option<AntiAfk>,
    #[ts(optional)]
    pub discord: Option<DiscordEvents>,
    #[ts(optional)]
    pub auto_update: Option<bool>,
    #[ts(optional)]
    pub self_update: Option<bool>,
    #[ts(optional)]
    pub auto_install: Option<bool>,
    #[ts(optional)]
    pub discord_presence: Option<bool>,
    #[ts(optional)]
    pub online_count: Option<bool>,
    #[ts(optional)]
    pub rolimons_values: Option<bool>,
    #[ts(optional)]
    pub minimize_on_launch: Option<bool>,
    #[ts(optional)]
    pub panic_hotkey: Option<String>,
    #[ts(optional)]
    pub clean_logs: Option<bool>,
    #[ts(optional)]
    pub fps_cap: Option<u32>,
    #[ts(optional)]
    pub low_graphics: Option<bool>,
    #[ts(optional)]
    pub lighter_rendering: Option<bool>,
    #[ts(optional)]
    pub render_flags: Option<RenderFlags>,
    #[ts(optional)]
    pub custom_flags: Option<BTreeMap<String, String>>,
    #[ts(optional)]
    pub custom_flags_scope: Option<FlagScope>,
    #[ts(optional)]
    pub lock_purchases: Option<bool>,
    #[ts(optional)]
    pub micro_width: Option<u32>,
    #[ts(optional)]
    pub micro_height: Option<u32>,
    #[ts(optional)]
    pub tiny_on_launch: Option<bool>,
    #[ts(optional)]
    pub allow_public_networks: Option<bool>,
    #[ts(optional)]
    pub language: Option<String>,
}

/// What a Roblox log clean-up deleted (`logs_clean`).
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogsCleaned {
    pub files: u32,
    #[ts(type = "number")]
    pub bytes: u64,
}
