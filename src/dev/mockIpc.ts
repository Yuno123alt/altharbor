// Dev-only fake backend so the UI can be previewed in a normal browser (`npm run dev`).
// main.tsx loads it only when import.meta.env.DEV and there is no Tauri runtime.
// Master password for the fake vault: "password". A pasted cookie containing "bad" is rejected.
// Launching as "Watch 1" fails with an expired cookie; "Shipwright" launches through a bootstrapper.
// A username containing "nobody" doesn't exist.
// Launched clients start, join and play on timers; one fake Roblox client is already running,
// so turning multi-instance on first asks to close it.
// A bulk launch runs on timers too; "Watch 1" fails in it the same way and the batch goes on.
// Servers: place 1 doesn't exist; Gullwing Run (6388120915) sells no private servers; "Shipwright" may
// not join private servers. Without an account the public list allows 3 requests a minute, as Roblox does.
// "Deck 2"'s first client is kicked 20 s into its game; with auto-rejoin on it is closed and comes back once.
// Each kick is recorded as a disconnect, shown under the ended row in Running clients. "Kill all" ends everything.
// Monitor: each running client's CPU, memory and IO drift over time; "Deck 1"'s memory keeps growing (a leak).
// The bandwidth limit "applies" after a pretend admin prompt; 1234 kbit/s fails as a declined prompt.
// Moving the data folder to a path containing "bad" fails as a folder that already has a AltHarbor database.
// Anti-AFK (when on) "presses a key" in each opted-in client in a game every 20 s, so the time moves.
// Discord: any discord.com webhook URL is accepted; one whose token contains "deleted" fails the test.
import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type {
  AccountInfo, AccountStatus, AccountSummary, AccountValue, BulkProgress, BulkRequest, BulkStage, Crash, Favourite, GameInfo, GameServer, GameStats, Group, Instance, LimitedItem, PlayerStats, RolimonsItem,
  JoinCandidate, LaunchTarget, MultiInstanceStatus, ParsedInput, Presence, PrivateServer, PrivateServerBuy, PrivateServerPage, PrivateServerPatch, PrivateServerSettings, ServerOrder, ServerPage,
  RobloxClient, Settings, VaultMode,
} from "../api";
import type { AfkResult } from "../bindings/AfkResult";
import { decorate, seedRows, worstGroups } from "./worstCase";
import type { AfkState, AfkStatus, KeepAwakeStatus, SignupStatus, UpdateNotes, UpdateState } from "../api";

// Every number and account here is invented: say so on screen, so a preview can't pass for real readings.
{
  const badge = document.createElement("div");
  badge.textContent = "Preview · fake data";
  // Pages that label their own demo content (AfkView) look for this.
  (window as { __ALTHARBOR_MOCK__?: boolean }).__ALTHARBOR_MOCK__ = true;
  badge.setAttribute("role", "status");
  badge.style.cssText = "position:fixed;right:12px;bottom:44px;z-index:2147483647;padding:4px 10px;border-radius:999px;background:#b45309;color:#fff;font:600 12px/1.4 system-ui,sans-serif;pointer-events:none";
  document.body.append(badge);
}

const MIN = 60_000;
const DAY = 86_400_000;
const now = Date.now();

const groups: Group[] = [
  ...worstGroups.slice(0, new URLSearchParams(location.search).get("data") === "worst" ? 1 : 0),
  { id: 1, name: "crew", color: "#C6F432", sortOrder: 0 },
  { id: 2, name: "harvest", color: "#7AB0FF", sortOrder: 1 },
  { id: 3, name: "watch", color: "#5FE0C8", sortOrder: 2 },
  { id: 4, name: "market", color: "#FFA05C", sortOrder: 3 },
  { id: 5, name: "workshop", color: "#B49CFF", sortOrder: 4 },
];

const seed: [string, string, string, number, string | null, AccountStatus, number[], boolean][] = [
  ["Harbor", "Tide", "tidewright_ko", 6120447391, "#C6F432", "valid", [1], true],
  ["Deck 1", "Tide Deck", "tidewright_d1", 6120458810, "#7AB0FF", "valid", [2], false],
  ["Deck 2", "Tide Deck", "tidewright_d2", 6120463302, "#7AB0FF", "valid", [2], false],
  ["Purser", "Brine Purse", "brinepurse", 6087731294, "#FFA05C", "challenged", [4], true],
  ["Watch 1", "watch one", "lantern_watch1", 6151190427, "#5FE0C8", "valid", [3], false],
  ["Watch 2", "watch two", "lantern_watch2", 6151196658, "#5FE0C8", "invalid", [3], false],
  ["Shipwright", "Keelsmith", "keelsmith_ko", 6099320476, "#B49CFF", "valid", [5], false],
  ["", "spare hand", "spare_hand_ko", 6173342185, null, "valid", [5], false],
  ["Regatta", "Regatta Crew", "regatta_ko", 6164408753, "#FF8FC7", "unknown", [], false],
];

let accounts: AccountSummary[] = seedRows(seed).map(([alias, displayName, username, userId, color, status, groupIds, favourite], i) => ({
  id: i + 1,
  userId,
  username,
  displayName,
  alias,
  notes: i === 0 ? "Main account. Don't trade from here." : "",
  color,
  favourite,
  sortOrder: i,
  groupIds,
  status,
  statusCheckedAt: status === "unknown" ? null : now - (i + 2) * MIN,
  createdAt: now - (40 - i * 3) * DAY,
  allowDisconnect: false,
  launchArgs: null,
  discordMuted: false,
  fpsCap: i === 1 ? 15 : i === 0 ? Number(new URLSearchParams(location.search).get("mainfq")) || null : null,
  // ?mainfq marks the fictional main Full quality; ?mainfq=60 also gives it its own FPS cap.
  fullQuality: i === 0 && new URLSearchParams(location.search).has("mainfq"),
  main: i === 0,
  pinned: false,
  ban: null,
  cookieAt: now - 3 * DAY,
  customFlags: {},
})).map((a) => decorate(a, now));

let settings: Settings = {
  // Preview: `?style=christmas` (and `&decor=off`), `?theme=light`.
  theme: new URLSearchParams(location.search).get("theme") === "light" ? "light" : "dark",
  style: new URLSearchParams(location.search).get("style") === "christmas" ? "christmas" : "harbor",
  decorations: new URLSearchParams(location.search).get("decor") !== "off",
  accent: "", backgroundDim: 60, density: "detailed", autoLockMinutes: 15, clipboardClearSeconds: 30, cacheMinutes: 10,
  multiInstance: true, protectSharedLogin: true, launchDelayMs: 6000, autoRejoin: false, autoRestartOnCrash: false,
  breakerMax: 3, breakerWindowMin: 10, closeGraceS: 5, launchArgs: "", closeToTray: false,
  memRestartMb: 0, memThrottle: { mb: 0, cpuCap: 10 }, trimEveryMin: 0, autoSpread: false, fairCap: false,
  adaptive: { enabled: false, background: { cpuCap: 25, eco: true, trimEveryMin: null, affinity: null } }, bandwidthKbps: 0,
  // Two of the fictional accounts start with Use AFK on (Harbor, Deck 1), for the AFK page's preview.
  antiAfk: { intervalMin: 15, action: "zoom", userIds: [] },
  discord: { crash: true, hang: true, memRestart: true, disconnect: true, restart: true, breaker: true, batchDone: true, launch: false, statusEveryMin: 0, ping: "" },
  autoUpdate: false, selfUpdate: true, autoInstall: true, hideUsernames: false, startupDelayMin: 0, healthScanHours: 0, tabLayout: "top", discordPresence: true, onlineCount: true, minimizeOnLaunch: false, microWidth: 320, microHeight: 240, tinyOnLaunch: false, panicHotkey: "", cleanLogs: false, fpsCap: 0, lowGraphics: true, skipSplash: false, protectMain: true, muteOnLaunch: false, keepAwake: false, windowLayout: "off", lighterRendering: true, renderFlags: { msaa: "x1", texture: "lowest", mode: "default", graySky: false, noGrass: true, lowestFrm: true, pauseVoxelizer: false },
  customFlags: {}, customFlagsScope: "global", lockPurchases: true, rolimonsValues: false,
  allowPublicNetworks: true, language: new URLSearchParams(location.search).get("lang") ?? "",
};

// Outdated, so Settings offers the update and the Launch view warns before a batch.
let robloxClient: RobloxClient = {
  path: "C:\\Users\\you\\AppData\\Local\\Roblox\\Versions\\version-5e1f0c9a7d3b4e21\\RobloxPlayerBeta.exe",
  bootstrapper: false,
  version: "version-5e1f0c9a7d3b4e21",
  latest: "version-9ac8595712b447a7",
  outdated: true,
};
/** AltHarbor's self-update: the background check "finds" the next minor version 10 s after start. */
const APP_VERSION: string = import.meta.env.APP_VERSION;
const NEXT_VERSION = APP_VERSION.replace(/^(\d+)\.(\d+)\..*$/, (_, a, b) => `${a}.${Number(b) + 1}.0`);
/** The website's demo (`npm run build:demo`) never invents a AltHarbor release or usage numbers visitors could believe. */
const DEMO = import.meta.env.MODE === "demo";
let appUpdate: string | null = null;
/** The update dialog's states (`self_update::UpdateState`); `?update=available|downloading|ready|roblox|failed|installing` starts in one. */
const UPDATE_NOTES: UpdateNotes = {
  added: ["Example note: a central menu for pages and tools."],
  improved: ["Example note: clearer session and resource views."],
  fixed: ["Example note: more consistent start-up and navigation."],
  removed: [],
};
const UPDATE_SIZE = 40_000_000;
// Dev only (?update=…&worst): the worst realistic release a manifest allows (break-ui review).
if (new URLSearchParams(location.search).has("worst")) {
  UPDATE_NOTES.added = Array.from({ length: 14 }, (_, i) => `Example note ${i + 1}: accounts from a .roalt backup made on another PC keep their groups, favourites, launch arguments and per-account FPS caps when imported.`);
  UPDATE_NOTES.fixed = ["Example: https://github.com/example-owner/altharbor-releases-private-channel/releases/download/v10.12.103/altharbor-10.12.103-windows-x64.exe no longer breaks the layout."];
  UPDATE_NOTES.removed = ["Example: x"];
}
let updateState: UpdateState = { state: "idle" };
let downloadTimer = 0;
const setUpdate = (s: UpdateState) => {
  updateState = s;
  void emit("app://update-state", s);
};
const updateParam = new URLSearchParams(location.search).get("update");
if (updateParam && !DEMO) {
  appUpdate = NEXT_VERSION;
  const v = new URLSearchParams(location.search).has("worst") ? "10.12.103" : NEXT_VERSION;
  updateState =
    updateParam === "downloading"
      ? { state: "downloading", version: v, done: UPDATE_SIZE * 0.62, total: UPDATE_SIZE }
      : updateParam === "ready"
        ? { state: "ready", version: v, notes: UPDATE_NOTES, robloxClients: 0, installOnQuit: true }
        : updateParam === "roblox"
          ? { state: "ready", version: v, notes: UPDATE_NOTES, robloxClients: 3, installOnQuit: true }
          : updateParam === "failed"
            ? { state: "failed", why: new URLSearchParams(location.search).has("worst") ? String.raw`An AltHarbor update didn't finish and its recovery copy is missing. Rename C:\Users\Aleksandra.Wisniewska-Kowalczyk\AppData\Local\Programs\AltHarbor\altharbor.exe.old back to C:\Users\Aleksandra.Wisniewska-Kowalczyk\AppData\Local\Programs\AltHarbor\altharbor.exe to return to the previous version.` : `AltHarbor ${v} couldn't start, so you're back on ${APP_VERSION}. Nothing you saved was lost. (exited before it was healthy (exit code: 3))` }
            : updateParam === "installing"
              ? { state: "installing", version: v }
              : { state: "available", version: v, notes: UPDATE_NOTES, size: UPDATE_SIZE };
}
// Dev only, for the update offer (fake data): &find=<seconds> sets when the background check
// "finds" the release (default 10), &periodic repeats that finding every 6 s (duplicate offers),
// &nonotes gives it no release notes, &check=current|fail sets what Check now answers.
// &quiet: no background find, so captures show no pretend update.
const offerParams = new URLSearchParams(location.search);
if (offerParams.has("nonotes")) for (const k of ["added", "improved", "fixed", "removed"] as const) UPDATE_NOTES[k] = [];
const backgroundFind = () => {
  if (DEMO || !settings.selfUpdate || offerParams.has("quiet")) return;
  if (["downloading", "ready", "installing"].includes(updateState.state)) return;
  appUpdate = NEXT_VERSION;
  setUpdate({ state: "available", version: NEXT_VERSION, notes: UPDATE_NOTES, size: UPDATE_SIZE });
  void emit("app://update", { current: APP_VERSION, available: appUpdate });
};
setTimeout(() => {
  if (appUpdate && !offerParams.has("periodic")) return;
  backgroundFind();
  if (offerParams.has("periodic")) setInterval(backgroundFind, 6_000);
}, Number(offerParams.get("find") ?? 10) * 1000);
/** The fake vault's Discord webhook (the real one is encrypted; the UI only ever sees its id's end). */
/** `roblox_install` runs: launches and a second install are refused, as in Rust. */
let installing = false;
/** Closes the mock sign-in window under way. */
let cancelLogin: (() => void) | null = null;
let shutdownAt: number | null = null;
let background = new ArrayBuffer(0);
const INSTALLING = "Roblox is being installed. Launch again once it is done.";
let webhook: { id: string; token: string } | null = null;
const WEBHOOK = /^https:\/\/(?:(?:ptb|canary)\.)?discord(?:app)?\.com\/api\/webhooks\/(\d{1,25})\/([A-Za-z0-9_-]{1,128})$/;
const discordStatus = () => ({ configured: webhook !== null, webhook: webhook && `…${webhook.id.slice(-4)}` });
let bandwidthActive = false;
/** Fake metrics: a wave per client, so the sparklines move. */
function fakeMetrics() {
  const t = Date.now() / 1000;
  return instances.filter((i) => i.state !== "exited").map((i, n) => {
    const age = (Date.now() - i.startedAt) / 1000;
    const leak = i.accountId === 2 ? age * 4 : 0;
    const wave = (p: number) => (Math.sin(t / p + n * 1.7) + 1) / 2;
    const capped = i.limits.cpuCap ?? 100;
    return {
      instanceId: i.id, pid: i.pid,
      cpuPct: age < 2 ? null : Math.min(capped, 2 + 9 * wave(7) + 3 * Math.random()) * (i.limits.eco ? 0.7 : 1),
      memoryMb: 600 + 250 * wave(23) + leak * 0.8,
      privateMb: 900 + 120 * wave(31) + leak,
      readBps: age < 2 ? null : 20_000 + 400_000 * wave(5) * Math.random(),
      writeBps: age < 2 ? null : 5_000 + 60_000 * wave(9),
      gpuPct: age < 2 ? null : 1 + 6 * wave(11),
      gpuMemMb: 190 + 40 * wave(29),
    };
  });
}
/** Clients hidden by Minimize: still drawing, as `window::ghost`. */
const ghosts = new Set<string>();
let thumbSeq = 0;
type FakeShot = { seq: number; w: number; h: number; rgba: Uint8ClampedArray; at: number };
/** Each client's newest picture, kept like `capture::SHOTS`. */
const shots = new Map<string, FakeShot>();
/** To see what the mock doesn't get into by itself, from the console:
 * `mockPreview.set(instanceId, "pending" | "unsupported" | "stale" | "minimized")`. */
const previewForced = new Map<string, "pending" | "unsupported" | "stale" | "minimized">();
(window as unknown as { mockPreview: typeof previewForced }).mockPreview = previewForced;
/** As `window::Preview::to_bytes`: the header, then the pixels unless they are `known`. */
function thumbReply(i: Instance, status: number, known: number, shot?: FakeShot) {
  const pixels = shot && shot.seq !== known ? shot.rgba : null;
  const buf = new ArrayBuffer(24 + (pixels?.length ?? 0));
  const head = new DataView(buf);
  head.setUint32(0, shot?.w ?? 0, true);
  head.setUint32(4, shot?.h ?? 0, true);
  head.setUint32(8, status, true);
  head.setUint32(12, ghosts.has(i.id) ? 1 : 0, true);
  head.setUint32(16, shot?.seq ?? 0, true);
  head.setUint32(20, shot ? Date.now() - shot.at : 0, true);
  if (pixels) new Uint8ClampedArray(buf, 24).set(pixels);
  return buf;
}
/** A fake 4:3 picture of a client's window: a moving sky over a green baseplate. */
function fakeShot(i: Instance, w: number): FakeShot {
  const h = Math.round((w * 3) / 4);
  const px = new Uint8ClampedArray(w * h * 4);
  const shift = (Date.now() / 40 + i.accountId * 60) % w;
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const o = (y * w + x) * 4;
      const ground = y > h * 0.62;
      const block = !ground && Math.abs(((x + shift) % w) - w / 2) < w / 14 && y > h * 0.45;
      px[o] = ground ? 70 : block ? 200 : 110 + (y / h) * 80;
      px[o + 1] = ground ? 150 : block ? 60 : 170 + (y / h) * 60;
      px[o + 2] = ground ? 70 : block ? 60 : 240;
      px[o + 3] = 255;
    }
  return { seq: ++thumbSeq, w, h, rgba: px, at: Date.now() };
}
const crashes: Crash[] = [];
// Instances: a stranger client blocks multi-instance until "Close Roblox".
let strangerRunning = true;
let lockHeld = false;
let instances: Instance[] = [];
const instancesChanged = () => {
  void emit("instances://changed");
  mirrorBatch();
};
const multiStatus = (): MultiInstanceStatus => {
  const blockedBy = lockHeld ? [] : [...(strangerRunning ? [9120] : []), ...instances.filter((i) => i.state !== "exited").map((i) => i.pid)];
  const message = !settings.multiInstance || lockHeld ? null
    : blockedBy.length ? "Roblox is already running. Close it (including its tray icon) to run several clients."
    : "Multi-instance isn't active yet. Turn it off and on again to retry.";
  return { enabled: settings.multiInstance, active: lockHeld, protectSharedLogin: settings.protectSharedLogin, blockedBy, message };
};
// A client launched without the lock owns Roblox's singleton event; clients started under the
// lock don't block taking it again.
let eventHolder: string | null = null;
const retakeLock = () => {
  const holder = instances.some((i) => i.id === eventHolder && i.state !== "exited");
  if (settings.multiInstance && !lockHeld && !strangerRunning && !holder) lockHeld = true;
};
function endInstance(id: string, note: string) {
  const i = instances.find((x) => x.id === id);
  if (!i || i.state === "exited") return;
  i.state = "exited";
  i.endedAt = Date.now();
  i.note = note;
  instancesChanged();
}
/** The last performance profile "saved" in the preview (performance_export). */
let lastProfile: string | null = null;
const PERF_KEYS = ["fpsCap", "lowGraphics", "lighterRendering", "renderFlags", "minimizeOnLaunch", "muteOnLaunch", "microWidth", "microHeight", "tinyOnLaunch", "memRestartMb", "memThrottle", "trimEveryMin", "autoSpread", "fairCap", "adaptive"] as const;

function perfProfile(previewFps: number) {
  const s: Record<string, unknown> = {};
  for (const k of PERF_KEYS) s[k] = settings[k];
  return JSON.stringify({ format: "roalt-performance", version: 1, exportedAt: Date.now(), settings: { ...s, previewFps } }, null, 2);
}

/** The profile in `text` as performance_parse returns it, or the error message. */
function perfParse(text: string): Record<string, unknown> | string {
  const refused = "This isn't a AltHarbor performance profile.";
  let file: { format?: unknown; version?: number; settings?: Record<string, unknown> };
  try {
    file = JSON.parse(text);
  } catch {
    return refused;
  }
  if (file?.format !== "roalt-performance") return refused;
  if ((file.version ?? 0) > 1) return "This profile was made by a newer AltHarbor; update AltHarbor first.";
  const p = file.settings ?? {};
  const fps = p.fpsCap as number | undefined;
  if (fps && (fps < 5 || fps > 360)) return "The FPS cap must be 0 (off) or 5 to 360.";
  const mem = p.memRestartMb as number | undefined;
  if (mem && mem < 512) return "The memory limit must be 0 (off) or 512 to 65 536 MB.";
  const out: Record<string, unknown> = {};
  for (const k of PERF_KEYS) if (p[k] !== undefined && p[k] !== null) out[k] = p[k];
  if ([5, 15, 30, 60].includes(p.previewFps as number)) out.previewFps = p.previewFps;
  return out;
}

function track(accountId: number, pid: number, target: LaunchTarget, placeId: number | null, viaBootstrapper: boolean, rejoins = 0, fpsCap: number | null = null) {
  // Without the lock a new client replaces the running one, as Roblox does.
  if (!lockHeld) for (const old of instances) endInstance(old.id, "Replaced by another Roblox client");
  const i: Instance = {
    id: crypto.randomUUID(), accountId, pid, state: "starting", target, placeId, jobId: null,
    startedAt: Date.now(), endedAt: null, viaBootstrapper, note: null, rejoins, limits: { cpuCap: null, eco: false, trimEveryMin: null, affinity: null },
    antiAfk: true, afkAt: null, throttled: false, micro: false, fpsCap, relaunching: false, relaunchProblem: null, relaunchWaiting: false, signInProblem: false, appliedLimits: { cpuCap: 25, eco: true, affinity: null, trimEveryMin: 15 },
  };
  instances.push(i);
  if (!lockHeld) eventHolder = i.id;
  instancesChanged();
  const step = (ms: number, f: () => void) => setTimeout(() => { if (i.state !== "exited") { f(); instancesChanged(); } }, ms);
  step(1500, () => { i.state = "joining"; });
  step(4000, () => { i.state = "inGame"; i.jobId = target.kind === "server" ? target.jobId : crypto.randomUUID(); i.placeId ??= 1818; });
  if (accountId === 3 && rejoins === 0) setTimeout(() => kick(i), 24_000);
  return i;
}
/** As instances::rejoin: a disconnected client is closed after the launch delay and the same
 * account launched into the same target again. */
function kick(i: Instance) {
  if (i.state === "exited") return;
  i.state = "disconnected";
  crashes.unshift({
    id: crashes.length + 1, instanceId: i.id, accountId: i.accountId, kind: "disconnect", at: Date.now(), uptimeMs: Date.now() - i.startedAt,
    reason: "Sending disconnect with reason: 267", placeId: i.placeId, hasLog: true,
  });
  instancesChanged();
  if (!settings.autoRejoin || find(i.accountId)?.allowDisconnect) return;
  setTimeout(() => {
    const a = find(i.accountId);
    if (i.state !== "disconnected") return;
    const busy = instances.some((x) => x.id !== i.id && x.accountId === i.accountId && x.state !== "exited" && x.state !== "disconnected");
    if (!a || !settings.autoRejoin || (batch && !batch.done) || busy) return;
    endInstance(i.id, "Closed");
    void emit("app://notice", { error: false, message: `${a.alias || a.displayName} was disconnected and is rejoining.` });
    retakeLock();
    track(a.id, 14000 + Math.floor(Math.random() * 9000), i.target, i.placeId, i.viaBootstrapper, i.rejoins + 1, i.fpsCap);
  }, settings.launchDelayMs);
}
// Debug tab: altharbor.log as tauri-plugin-log writes it, and a new line every few seconds.
const LEVEL_NAMES = ["", "TRACE", "DEBUG", "INFO", "WARN", "ERROR"];
const fakeLog: string[] = [];
function logLine(level: number, target: string, message: string, live = true) {
  const d = new Date();
  const line = `[${d.toISOString().slice(0, 10)}][${d.toTimeString().slice(0, 8)}][${target}][${LEVEL_NAMES[level]}] ${message}`;
  fakeLog.push(line);
  if (live) emit("log://log", { level, message: line });
}
[
  [3, "roalt", "multi-instance not active at start: another client holds the singleton"],
  [4, "roalt::roblox_api", "users.roblox.com/v1/users/authenticated: HTTP 401, code Some((0, 0)): This cookie is not valid or has expired. Sign in again."],
  [3, "roalt::commands", "account 3 marked Invalid: This cookie is not valid or has expired. Sign in again."],
  [2, "roalt::instances::tracker", "instance 7f3a: client log not readable: The process cannot access the file"],
  [5, "roalt", "panic in thread tokio-runtime-worker at src/instances/tracker.rs:612:9: index out of bounds"],
  [4, "roblox", "account 2 instance 7f3a: [FLog::Error] Texture failed to load (x3)"],
].forEach(([l, t, m]) => logLine(l as number, t as string, m as string, false));
setInterval(() => logLine(1 + Math.ceil(Math.random() * 4), "roalt::mock", "periodic mock line"), 4000);

// ---- AFK (as instances::afk, simplified): the "backend" schedules; the page only shows it ----
// ?afk=running starts it on load; ?afk=issues also shows a waiting and a failed account with results.
const afk = { running: false, nextAt: null as number | null, sending: null as number | null, recent: [] as AfkResult[], issues: new Map<number, [AfkState, string | null]>() };
const afkClients = () => instances.filter((i) => i.state === "inGame" && i.antiAfk && settings.antiAfk.userIds.includes(find(i.accountId)?.userId ?? -1));
/** Keep PC awake in the preview, fake: `?awake=waiting|active|unavailable` turns it on and picks what it shows. */
function keepAwakeStatus(): KeepAwakeStatus {
  if (!settings.keepAwake) return { state: "off", clients: 0, reason: null };
  const want = new URLSearchParams(location.search).get("awake");
  if (want === "active") return { state: "active", clients: 3, reason: null };
  if (want === "unavailable") return { state: "unavailable", clients: 3, reason: "Windows didn't accept the request to stay awake." };
  return { state: "waiting", clients: 0, reason: null };
}

/** The signup assistant in the preview, fake: `?signup=A..G` opens on that state of the design. */
const SIGNUP_EMPTY: SignupStatus = { phase: "details", username: "", birthday: null, hasPassword: false, waitingSince: null, stop: null, stopDetail: null, identity: null, keepSecs: null, saving: false, saved: null };
const FAKE_ID = { token: "mock", userId: 9_100_200_001, username: "harborfox_27", displayName: "harborfox_27", matchesRequested: true, alreadyStored: false, storedUnchecked: false };
const SIGNUP_PRESETS: Record<string, Partial<SignupStatus>> = {
  A: { username: "harborfox_27", birthday: { year: 2001, month: 2, day: 9 }, hasPassword: true },
  C: { phase: "waiting", username: "harborfox_27", birthday: { year: 2001, month: 2, day: 9 }, hasPassword: true, waitingSince: Date.now() - 3 * 60_000 },
  D: { phase: "interrupted", username: "harborfox_27", birthday: { year: 2001, month: 2, day: 9 }, hasPassword: true, stop: "closed" },
  E: { phase: "review", username: "harborfox_27", hasPassword: true, identity: FAKE_ID, keepSecs: 27 * 60 },
  "E-fail": { phase: "review", username: "harborfox_27", hasPassword: true, identity: FAKE_ID, keepSecs: 27 * 60 },
  F: { phase: "review", username: "harborfox_27", hasPassword: true, identity: { ...FAKE_ID, username: "fox_alt_19", displayName: "fox_alt_19", matchesRequested: false }, keepSecs: 27 * 60 },
  "F-stored": { phase: "review", username: "harborfox_27", hasPassword: true, identity: { ...FAKE_ID, alreadyStored: true }, keepSecs: 27 * 60 },
  "F-unchecked": { phase: "review", username: "harborfox_27", hasPassword: true, identity: { ...FAKE_ID, storedUnchecked: true }, keepSecs: 27 * 60 },
  G: { phase: "saved", saved: { accountId: 1, username: "harborfox_27" } },
};
// ?seen: renders without the What's New dialog (headless captures can't click it away).
if (new URLSearchParams(location.search).has("seen")) {
  try { localStorage.setItem("altharbor.whatsNew.seen", "999.0.0"); } catch { /* storage blocked */ }
}
let signup: SignupStatus = { ...SIGNUP_EMPTY, ...SIGNUP_PRESETS[new URLSearchParams(location.search).get("signup") ?? ""] };
let signupFailedOnce = false;
const signupStatus = (): SignupStatus => ({ ...signup });

function afkStatus(): AfkStatus {
  const on = (id: number) => settings.antiAfk.userIds.includes(find(id)?.userId ?? -1);
  return {
    running: afk.running, action: settings.antiAfk.action, intervalMin: settings.antiAfk.intervalMin,
    nextAtMs: afk.running ? afk.nextAt : null,
    accounts: accounts.map((a) => {
      const inGame = afkClients().some((i) => i.accountId === a.id);
      const issue = afk.issues.get(a.id);
      const state: AfkState = !on(a.id) ? "off" : !afk.running || !inGame ? "ready" : afk.sending === a.id ? "sendingInput" : issue ? issue[0] : "scheduled";
      return { accountId: a.id, on: on(a.id), state, detail: on(a.id) && afk.running && !inGame ? "Not in a game" : (on(a.id) && afk.running && issue?.[1]) || null };
    }),
    recent: afk.recent,
  };
}
const afkChanged = () => void emit("afk://status", afkStatus());
setInterval(() => {
  // Clients come and go in the preview: the page hears it, as from instances::afk::publish.
  if (afk.running && Date.now() % 2000 < 1000) afkChanged();
  if (!afk.running || afk.nextAt === null || Date.now() < afk.nextAt) return;
  const what = settings.antiAfk.action === "zoom" ? "Zoom nudge" : "F13 key";
  for (const i of afkClients()) {
    if (afk.issues.get(i.accountId)?.[0] === "failed") continue;
    i.afkAt = Date.now();
    afk.recent.unshift({ atMs: Date.now(), accountId: i.accountId, ok: true, note: `${what} sent` });
  }
  afk.recent = afk.recent.slice(0, 20);
  afk.nextAt = Date.now() + settings.antiAfk.intervalMin * 60_000;
  instancesChanged();
  afkChanged();
}, 1000);
// Fake recovery code: "ABC-DEF-234" until a new one is made.
const vault = { mode: "master" as VaultMode, locked: false, password: "password", recovery: "ABC-DEF-234" };
const normalCode = (s: string) => s.replace(/[-\s]/g, "").toUpperCase();
function fakeRecoveryCode() {
  const pick = () => "23456789ABCDEFGHJKMNPQRSTUVWXYZ"[Math.floor(Math.random() * 31)];
  return Array.from({ length: 3 }, () => pick() + pick() + pick()).join("-");
}
const FAKE_COOKIE = "_|WARNING:-DO-NOT-SHARE-THIS.--DEV-PREVIEW-FAKE-VALUE|_" + "0F1E2D3C4B5A69788796A5B4C3D2E1F0".repeat(6);

type Args = Record<string, any>;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const fail = (kind: string, message: string) => Promise.reject({ kind, message });
const MOVE_BUSY = "Wait for the running launch, batch or auto-rejoin to finish, then move the data folder.";
const changed = () => void emit("accounts://changed");
const find = (id: number) => accounts.find((a) => a.id === id);

function addFake(username: string): AccountSummary {
  const id = Math.max(0, ...accounts.map((a) => a.id)) + 1;
  const a: AccountSummary = {
    id, userId: 6000000000 + id, username, displayName: username.replace(/_/g, " "), alias: "", notes: "", color: null,
    favourite: false, sortOrder: accounts.length, groupIds: [], status: "valid", statusCheckedAt: Date.now(), createdAt: Date.now(),
    allowDisconnect: false, launchArgs: null, discordMuted: false, fpsCap: null, fullQuality: false, main: false, pinned: false, ban: null, cookieAt: Date.now(), customFlags: {},
  };
  accounts.push(a);
  changed();
  return a;
}

// ---------- M2: headshots, presence, account info ----------

/** A blocky head on a transparent background, so the account colour shows behind it. */
function headshot(seed: number) {
  const skin = ["#F2C7A5", "#D9A273", "#B97A4A", "#7E4E2D", "#FBE0C4"][seed % 5];
  const cap = ["#1E3A8A", "#0F766E", "#9A3412", "#6D28D9", "#334155"][seed % 7 % 5];
  const coat = ["#475569", "#2563EB", "#0E7490", "#A16207", "#BE123C"][seed % 11 % 5];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect x="9" y="35" width="30" height="13" rx="5" fill="${coat}"/><rect x="12" y="11" width="24" height="24" rx="7" fill="${skin}"/><rect x="10" y="8" width="28" height="7" rx="3" fill="${cap}"/><circle cx="19" cy="22" r="1.8" fill="#111"/><circle cx="29" cy="22" r="1.8" fill="#111"/><path d="M19 28q5 3 10 0" stroke="#111" stroke-width="1.6" fill="none"/></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
const NO_HEADSHOT = 8; // shows the initials fallback

const SKY: Presence = {
  kind: "inGame", lastLocation: "Lantern Reef", placeId: 6201457734, rootPlaceId: 6201457734, universeId: 2207731459,
  gameId: "8f3a1c2e-77b0-4c1d-9e52-0b6c1d3fa911",
};
const OBBY: Presence = {
  kind: "inGame", lastLocation: "Gullwing Run", placeId: 6388120915, rootPlaceId: 6388120915, universeId: 2650339475,
  gameId: "1c0e9b44-3a2f-4f6e-a1d8-55e0c2b97a03",
};
const plain = (kind: Presence["kind"], lastLocation: string | null = null): Presence =>
  ({ kind, lastLocation, placeId: null, rootPlaceId: null, universeId: null, gameId: null });
const PRESENCE: Record<number, Presence> = { 1: SKY, 2: plain("online", "Website"), 3: SKY, 5: OBBY, 7: plain("studio", "Studio") };
const presenceOf = (a: AccountSummary) => PRESENCE[a.id] ?? plain("offline");

const ABOUT: Record<number, string> = {
  1: [
    "Builder and scripter. Lantern Reef team since 2019.",
    "Commissions open for maps, UI and small systems; message me first.",
    "No trades, no group invites, please. Alts: tidewright_d1, tidewright_d2, regatta_ko.",
    "If you find a bug in one of my games, the group wall is the fastest way to reach me.",
  ].join("\n"),
  4: "Fair trades only. Check my rap before asking.",
  7: "Studio account for testing places.",
};

const infos = new Map<number, AccountInfo>();

function makeInfo(a: AccountSummary): AccountInfo {
  const i = a.id;
  const r = (n: number) => (a.userId % 9973) * (i + 3) % n;
  // A dead cookie still gets the public parts, like the real backend.
  const missing = a.status === "invalid" ? ["robux", "presence", "email", "2-step"] : [];
  if (i === NO_HEADSHOT) missing.push("avatar");
  const has = (part: string) => !missing.includes(part);
  return {
    accountId: i, userId: a.userId, username: a.username, displayName: a.displayName,
    description: ABOUT[i] ?? "",
    created: new Date(now - (420 + r(2400)) * DAY).toISOString(),
    isBanned: i === 9,
    verifiedBadge: i === 1,
    headshotUrl: has("avatar") ? headshot(a.userId) : null,
    robux: has("robux") ? (i === 1 ? 1_284_500 : r(15000)) : null,
    subscription: i === 1 ? "plus" : i === 4 ? "premium" : "none",
    friends: r(200), followers: r(1500), following: r(90),
    emailVerified: has("email") ? i % 3 !== 2 : null,
    twoStepMethods: has("2-step") ? (i % 4 === 3 ? [] : ["Authenticator", "Email"].slice(0, 1 + (i % 2))) : null,
    presence: has("presence") ? presenceOf(a) : null,
    fetchedAt: Date.now(),
    unavailable: missing,
  };
}

// ---------- M3: target parsing, launch, favourites, join ----------

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const SHARE_TYPES = ["Server", "ExperienceInvite", "ExperienceDetails", "ExperienceAffiliate", "ExperienceEvent", "Profile"];
const idOf = (v?: string) => (v && /^\d{1,15}$/.test(v) && Number(v) > 0 ? Number(v) : null);
const target = (t: LaunchTarget): ParsedInput => ({ kind: "target", target: t });
const bad = (reason: string): ParsedInput => ({ kind: "invalid", reason });
const follow = (v?: string) => (idOf(v) ? target({ kind: "followUser", userId: Number(v) }) : bad("That user ID isn't valid."));

/** A small stand-in for launcher::target::parse (the real rules: src-tauri/src/launcher/target.rs). */
function parseTarget(raw: string): ParsedInput {
  const s = raw.trim().replace(/^<|>$/g, "");
  if (!s) return bad("Paste a game link, an ID or @username.");
  if (idOf(s)) return target({ kind: "place", placeId: Number(s), launchData: null });
  if (UUID.test(s)) return { kind: "jobIdOnly", jobId: s.toLowerCase() };
  if (/^@?[A-Za-z0-9_]{3,20}$/.test(s)) return { kind: "username", name: s.replace(/^@/, "") };
  if (/^roblox-(player|studio)/i.test(s)) return bad("That launch link carries a sign-in ticket. Paste the game link instead.");
  let u: URL;
  try {
    u = new URL(/^[a-z][a-z0-9+.-]*:/i.test(s) ? s : `https://${s}`);
  } catch {
    return bad("That doesn't look like a link.");
  }
  // First occurrence of a key wins, as in the real parser.
  const q = new Map([...u.searchParams].reverse().map(([k, v]) => [k.toLowerCase(), v]));
  if (u.protocol === "roblox:") {
    const route = `${u.host}${u.pathname}`.replace(/^\/+|\/+$/g, "").toLowerCase();
    if (route === "" || route === "experiences/start") return fromQuery(q);
    if (route === "navigation/share_links") return share(q);
    if (route === "navigation/profile") return follow(q.get("userid"));
    if (route === "navigation/game_details") {
      const universeId = idOf(q.get("gameid"));
      return universeId ? target({ kind: "universe", universeId }) : bad("That game ID isn't valid.");
    }
    return { kind: "unsupported", reason: "That Roblox app link doesn't open a game." };
  }
  if (!/^(www\.|web\.|m\.)?roblox\.com$/i.test(u.hostname)) return bad("Only roblox.com links work here.");
  const seg = u.pathname.split("/").filter(Boolean);
  if (seg.length > 1 && /^[a-z]{2}(-[a-z0-9]{2,4})?$/i.test(seg[0])) seg.shift();
  const [a = "", b] = seg.map((x) => x.toLowerCase());
  if (a === "games" && b === "start") return fromQuery(q);
  if (a === "games") return idOf(b) ? fromQuery(new Map([...q, ["placeid", b]])) : bad("That place ID isn't valid.");
  if (a === "share" || a === "share-links") return share(q);
  if (a === "users") return follow(b);
  return { kind: "unsupported", reason: "That roblox.com page isn't a game." };
}

function fromQuery(q: Map<string, string>): ParsedInput {
  const placeId = idOf(q.get("placeid") ?? q.get("id"));
  if (!placeId) return q.has("userid") ? follow(q.get("userid")) : bad("That place ID isn't valid.");
  const link = q.get("linkcode") ?? q.get("privateserverlinkcode");
  if (link !== undefined) return /^\d{1,64}$/.test(link) ? target({ kind: "privateLink", placeId, linkCode: link }) : bad("That private server link code isn't valid.");
  const access = q.get("accesscode");
  if (access !== undefined) return UUID.test(access) ? target({ kind: "privateAccess", placeId, accessCode: access.toLowerCase() }) : bad("That access code isn't valid.");
  const job = q.get("gameinstanceid");
  if (job !== undefined) return UUID.test(job) ? target({ kind: "server", placeId, jobId: job.toLowerCase() }) : bad("That job ID isn't valid.");
  return target({ kind: "place", placeId, launchData: q.get("launchdata") || null });
}

function share(q: Map<string, string>): ParsedInput {
  const code = q.get("code") ?? "";
  if (!/^[A-Za-z0-9_-]{1,128}$/.test(code)) return bad("That share link's code isn't valid.");
  if (q.get("v")?.toLowerCase() === "v2") return target({ kind: "shareLinkV2", code });
  if (!q.has("type")) return bad("That share link is missing its type.");
  const type = SHARE_TYPES.find((t) => t.toLowerCase() === q.get("type")?.toLowerCase());
  return type ? target({ kind: "shareLink", code, linkType: type }) : { kind: "unsupported", reason: "That share link isn't for a game." };
}

const FRIENDS: JoinCandidate[] = [
  { userId: 1203994411, username: "reefrunner_m", displayName: "Mara", accountId: null, presence: SKY },
  // In a game, but Roblox hides which server: picking this one follows.
  { userId: 998120347, username: "barnacle_bo", displayName: "Bo", accountId: null, presence: { ...OBBY, placeId: null, gameId: null } },
  { userId: 3001772200, username: "saltwhistle", displayName: "Sal", accountId: null, presence: plain("online", "Website") },
];

const favSeed: [string, LaunchTarget, number[]][] = [
  ["Lantern Reef", { kind: "place", placeId: 6201457734, launchData: null }, [1, 2, 3]],
  ["Lantern Reef · VIP", { kind: "shareLink", code: "7c1f0e9a2b4d4e61", linkType: "Server" }, [1]],
  ["Gullwing Run", { kind: "place", placeId: 6388120915, launchData: null }, [5]],
  ["Follow @tidewright_ko", { kind: "followUser", userId: 6120447391 }, [2]],
];
let favourites: Favourite[] = favSeed.map(([name, t, accountIds], i) => ({
  id: i + 1, name, target: t, accountIds, inTray: i === 0, sortOrder: i, lastUsedAt: null,
}));

const placeOfTarget = (t: LaunchTarget) => ("placeId" in t ? t.placeId : t.kind === "shareLink" ? SKY.placeId : null);

// ---------- M5: bulk launch, servers ----------

const EXPIRED = "This cookie is not valid or has expired. Sign in again.";
let batch: BulkProgress | null = null;
let batchCancel = false;
/** Bumped by launch_cancel, as Bulk::cancel_single. */
let singleCancels = 0;
function bulkChanged() {
  if (batch) void emit("bulk://progress", structuredClone(batch));
}
/** Started clients' stages follow their instances, as in launcher::bulk::stage_of. */
function mirrorBatch() {
  if (!batch || batch.done) return;
  let moved = false;
  for (const item of batch.items) {
    const i = instances.find((x) => x.id === item.instanceId);
    if (!i || item.stage.kind === "failed" || item.stage.kind === "cancelled") continue;
    const stage: BulkStage = i.state === "disconnected" && find(i.accountId)?.allowDisconnect
      ? { kind: "done" }
      : i.state === "disconnected" || i.state === "exited"
      ? { kind: "failed", message: i.note ?? (i.state === "exited" ? "Closed" : "Disconnected") }
      : { kind: i.state };
    if (stage.kind !== item.stage.kind) {
      item.stage = stage;
      moved = true;
    }
  }
  if (moved) bulkChanged();
}

/** A stable list of public servers per place. */
function fakeServers(placeId: number): GameServer[] {
  let seed = placeId % 2147483647 || 1;
  const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  const hex = (n: number) => Array.from({ length: n }, () => Math.floor(rnd() * 16).toString(16)).join("");
  return Array.from({ length: 140 }, () => ({
    id: `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`,
    playing: Math.floor(rnd() * 13), maxPlayers: 12, fps: Math.round((55 + rnd() * 5) * 10) / 10, ping: 30 + Math.floor(rnd() * 150), friendCount: null,
  }));
}
function serverPage(placeId: number, order: ServerOrder, excludeFull: boolean, limit: number, cursor?: string): ServerPage {
  const by: Record<ServerOrder, (a: GameServer, b: GameServer) => number> = {
    occupancyDesc: (a, b) => b.playing - a.playing,
    occupancyAsc: (a, b) => a.playing - b.playing,
    recommended: (a, b) => (a.ping ?? 0) - (b.ping ?? 0) + (b.playing - a.playing) * 10,
    bestLatency: (a, b) => (a.ping ?? 0) - (b.ping ?? 0),
  };
  const list = fakeServers(placeId).filter((s) => !excludeFull || s.playing < s.maxPlayers).sort(by[order]);
  const from = Number(cursor) || 0;
  // Pages overlap by 3, as Roblox's repeat servers.
  return { servers: list.slice(from, from + limit), nextCursor: from + limit < list.length ? String(from + limit - 3) : null };
}

// ---------- M6: server browser ----------

const SIGNED_IN_ONLY = "Pick an account to sort by Recommended or Best latency: Roblox only does that for a signed-in account.";
const ISLAND = `data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#7AB0FF"/><rect x="10" y="34" width="44" height="10" fill="#2E7D5B"/><rect x="18" y="44" width="28" height="8" fill="#8D5524"/><rect x="40" y="12" width="10" height="10" fill="#FFDBAC"/></svg>`,
)}`;
const GAMES: Record<number, [name: string, creator: string, universeId: number]> = {
  6201457734: ["Lantern Reef", "Lantern Reef Team", 2207731459],
  6388120915: ["Gullwing Run", "ObbyWorks", 2650339475],
};
function fakeGame(placeId: number): GameInfo {
  const [name, creator, universeId] = GAMES[placeId] ?? [`Test Place ${placeId}`, "AltHarbor Dev", 1_000_000 + (placeId % 9_000_000)];
  return {
    placeId, universeId, rootPlaceId: placeId, name, creator, maxPlayers: 12,
    playing: fakeServers(placeId).reduce((n, s) => n + s.playing, 0), visits: (placeId % 997) * 1_000_003,
    iconUrl: placeId === SKY.placeId ? ISLAND : null, privateServers: placeId !== OBBY.placeId,
  };
}
/** A game's details: six passes (one off sale), twelve badges (the last never won); Gullwing Run's
 * badge list is "cut short". */
function fakeStats(universeId: number): GameStats {
  const n = universeId % 97;
  const passNames = ["VIP", "Double Coins", "Radio", "Pet Slot", "Speed Coil", "Old Bundle"];
  const prices = [480, 299, 99, 150, 75, null];
  const badgeNames = ["Welcome", "First Island", "Sky High", "Collector", "Speedrunner", "Night Owl", "Shipwright", "Purser", "Champion", "Legend", "Mythic", "Impossible"];
  return {
    universeId, playing: 12_000 + n * 140, visits: 4_535_560_984 - n * 1_000_003, favourites: 2_985_238 - n * 1_001, maxPlayers: 12,
    created: "2019-07-14T19:26:21.347Z", updated: new Date(Date.now() - 2 * 86_400_000).toISOString(), genre: "RPG", subgenre: n % 2 ? "Action RPG" : null,
    upVotes: 96_236 - n * 10, downVotes: 15_161 + n * 7,
    passes: passNames.map((name, i) => ({ id: universeId * 10 + i, name, price: prices[i], iconUrl: i === 0 ? ISLAND : null })),
    badges: badgeNames.map((name, i) => ({ id: universeId * 100 + i, name, awarded: Math.round(5_000_000 / (i + 1) ** 2), awardedYesterday: Math.round(9_000 / (i + 1)), winRate: i === 11 ? 0 : 0.8 / (i + 1) ** 2.4, iconUrl: i === 0 ? ISLAND : null })),
    morePasses: false, moreBadges: universeId === GAMES[6388120915][2],
    ageRating: { label: n % 2 ? "Mild" : "Minimal", minimumAge: n % 2 ? 9 : null, descriptors: n % 2 ? ["Violence (Repeated/Mild)", "Fear (Occasional/Mild)"] : [] },
    avatarType: n % 3 ? "MorphToR15" : "PlayerChoice", copying: false, places: 1 + (n % 15),
    servers: Math.ceil((12_000 + n * 140) / 12), groupMembers: n % 2 ? 19_677_072 - n * 1_000 : null, archived: universeId === GAMES[6388120915][2],
  };
}

/** A player's profile: user 2 hides their inventory; any other id is a made-up player. */
function fakePlayer(userId: number): PlayerStats {
  const n = userId % 97;
  return {
    userId, name: userId === 156 ? "builderman" : `Player${userId}`, displayName: userId === 156 ? "builderman" : `Player ${userId}`,
    verified: userId === 156, banned: false, created: "2006-03-08T17:17:52.900Z", headshotUrl: ISLAND,
    friends: 120 + n, followers: 69_896_436 - n, following: 3 + n,
    presence: { kind: n % 3 === 0 ? 2 : n % 3, place: n % 3 === 0 ? "Lantern Reef" : null },
    groups: [
      { id: 8, name: "Builders Club", role: "Owner", members: 1_377_559 },
      { id: 3829, name: "Staff", role: "ROBLOX Staff", members: 302_968 },
    ],
    badges: [
      { id: 1, name: "Administrator", imageUrl: null },
      { id: 12, name: "Veteran", imageUrl: null },
    ],
    games: n % 2 ? [] : [{ universeId: 2207731459, placeId: 6201457734, name: "Lantern Reef", visits: 24_854 }],
    moreGames: false,
  };
}

// ---------- Limiteds ----------

const LIMITEDS: [assetId: number, name: string, rap: number][] = [
  [1029025, "The Classic ROBLOX Fedora", 431_023], [1365767, "Valkyrie Helm", 263_297], [1031429, "Domino Crown", 6_120_000],
  [20573078, "Shaggy", 1_438], [1125510, "The Void Star", 980_000], [19027209, "Perfectly Legitimate Business Hat", 42_100],
  [48474313, "Red Sparkle Time Fedora", 395_000], [1158416, "Sparkle Time Fedora", 22_500], [16630147, "Bluesteel Bathysphere", 7_800],
  [1081300, "Subspace Tripmine", 1_250], [4390891467, "Korblox Deathspeaker", 15_400], [11748356, "Clockwork's Headphones", 52_300],
];
const ROLI: Record<number, RolimonsItem> = {
  1029025: { value: 450_000, demand: 4, trend: 2, projected: false, hyped: false, rare: true, acronym: "CF" },
  1365767: { value: null, demand: 2, trend: 1, projected: true, hyped: false, rare: false, acronym: "Valk" },
  1031429: { value: 6_500_000, demand: 3, trend: 3, projected: false, hyped: true, rare: true, acronym: "DC" },
  1125510: { value: 1_100_000, demand: 1, trend: 0, projected: false, hyped: false, rare: false, acronym: null },
};
/** What each account holds as of its last count (`account_value`). */
const holdings = new Map<number, { fetchedAt: number; items: { assetId: number; name: string; copies: number; rap: number }[] }>();
function holdingsOf(a: AccountSummary) {
  // Main holds a lot (some twice), Trader nothing, the others a few.
  const picked = a.id === 1 ? LIMITEDS : a.alias === "Purser" ? [] : LIMITEDS.filter((_, i) => (i + a.id) % 4 === 0);
  return picked.map(([assetId, name, rap], i) => ({ assetId, name, rap, copies: a.id === 1 && i < 2 ? 2 : 1 }));
}
function valueOf(h: { fetchedAt: number; items: { assetId: number; name: string; copies: number; rap: number }[] }): AccountValue {
  const roli = settings.rolimonsValues;
  const items: LimitedItem[] = h.items.map((i) => ({ ...i, rolimons: roli ? (ROLI[i.assetId] ?? null) : null }));
  const worth = (i: LimitedItem) => i.rolimons?.value ?? i.rap;
  const top = [...items].sort((x, y) => worth(y) - worth(x)).slice(0, 10);
  return {
    count: items.reduce((n, i) => n + i.copies, 0), rap: items.reduce((n, i) => n + i.rap * i.copies, 0),
    value: roli ? items.reduce((n, i) => n + worth(i) * i.copies, 0) : null, top, partial: false, fetchedAt: h.fetchedAt,
  };
}

let guest = { minute: 0, calls: 0 };
/** Roblox's guest limit on the server list: 3 a minute, on a window aligned to the clock minute. */
function guestLimited() {
  const minute = Math.floor(Date.now() / MIN);
  guest = guest.minute === minute ? { minute, calls: guest.calls + 1 } : { minute, calls: 1 };
  return guest.calls > 3 ? Math.ceil(((minute + 1) * MIN - Date.now()) / 1000) : 0;
}
// Owner-side state of each private server; servers owned by a vault account get its userId.
const vips = new Map<number, { ownerId: number | null; ownerName: string | null; settings: PrivateServerSettings }>();
const bought: { vipServerId: number; ownerName: string }[] = [];
const boughtKeys = new Set<string>();
const NOT_OWNER = "Only the owner's account can change this.";
const NO_NAME = "A private server needs a name.";

function vipFor(vipServerId: number, name: string, ownerName: string | null) {
  if (!vips.has(vipServerId)) {
    const owner = accounts.find((x) => x.username === ownerName);
    vips.set(vipServerId, {
      ownerId: owner?.userId ?? (ownerName ? 1_000_000 + vipServerId : null),
      ownerName,
      settings: {
        vipServerId, name, active: true, friendsAllowed: true, allowedUsers: [],
        renews: false, expired: false, expires: new Date(now + 12 * DAY).toISOString(), price: 100,
      },
    });
  }
  return vips.get(vipServerId)!;
}

/** The server's settings when `accountId` is its (valid) owner, else the mock's refusal. */
function ownedVip(accountId: number, vipServerId: number) {
  const a = find(accountId);
  if (!a) return fail("notFound", "Not found.");
  if (a.status !== "valid") return fail("cookieInvalid", EXPIRED);
  const v = vips.get(vipServerId);
  return v && v.ownerId === a.userId ? v.settings : fail("invalid", NOT_OWNER);
}

function privatePage(placeId: number, a: AccountSummary): PrivateServerPage {
  const s = (vipServerId: number, name: string, ownerName: string | null, playing: number, maxPlayers: number, joinable: boolean): PrivateServer => {
    const v = vipFor(vipServerId, name, ownerName);
    return {
      vipServerId, name: v.settings.name, ownerId: v.ownerId, ownerName, playing, maxPlayers,
      jobId: playing ? crypto.randomUUID() : null, accessCode: joinable ? crypto.randomUUID() : null,
    };
  };
  const servers = placeId === OBBY.placeId ? [] : [
    s(70011, "Tide's cove", "tidewright_ko", 3, 12, true),
    s(70012, "Trade hub", "saltwhistle", 0, 12, true),
    s(70013, "Kai's friends only", "reefrunner_m", 11, 12, false),
    s(70014, "", null, 2, 8, false),
    ...bought.map((b) => s(b.vipServerId, "", b.ownerName, 0, 12, true)),
  ];
  return { servers, nextCursor: null, joinRestricted: a.username === "keelsmith_ko" };
}

// ?gate=1 / ?gate=rejoin: the launch gate is closed (fake reading), worded as instances::pressure says it.
const GATE_WHY = "Only 2900 MB of memory available (launches wait below 3072 MB).";
// The backend's tr!: a key from src-tauri/locales in the mock's language (?lang=), placeholders filled.
const RUST_CATALOGS = import.meta.glob<Record<string, unknown>>("../../src-tauri/locales/*.json", { eager: true, import: "default" });
const rustTr = (key: string, args: Record<string, string | number>) => {
  const text = RUST_CATALOGS[`../../src-tauri/locales/${settings.language}.json`]?.[key];
  return (typeof text === "string" ? text : key).replace(/\{(\w+)\}/g, (m, k: string) => (k in args ? String(args[k]) : m));
};
let gateClosed = new URLSearchParams(location.search).get("gate") === "1";
// shortcut: a rough copy of diagnostics::safe_text for the fake-data app only (no Rust here); the real
// masking is tested in diagnostics.rs and checked in the desktop build. Keep the word list in step.
const MOCK_SENSITIVE = ["gameinfo", "ticket", "placelauncher", "roblosecurity", "cookie", "accesscode", "linkcode", "authorization", "bearer", "joinscript", "webhook", "password", "token", "_|warning:", "recovery_code", "recovery code"];
function mockSafeText(text: string) {
  const names = accounts.flatMap((a) => [a.username, a.displayName, a.alias]).filter(Boolean).sort((x, y) => y.length - x.length);
  const named = names.length ? new RegExp(names.map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "gi") : null;
  return text.split("\n").map((line) => {
    const lower = line.toLowerCase();
    if (MOCK_SENSITIVE.some((w) => lower.includes(w))) return "…";
    const out = line
      .replace(/([\\/]users[\\/]+)[^\\/"',]+/gi, "$1…")
      .replace(/(https?:\/\/[^\s"']*?\?)[^\s"']*/g, "$1…")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, "…");
    return named ? out.replace(named, "…") : out;
  }).join("\n");
}
// Dev only: lets a check ease the pretend memory gate, as the real one eases when memory frees.
(window as { __altharborMock?: object }).__altharborMock = { easeGate: () => void (gateClosed = false) };

async function runBatch(b: BulkProgress, favouriteId: number | null, fpsCap: number | null) {
  const until = async (ok: () => boolean, ms: number) => {
    for (const end = Date.now() + ms; Date.now() < end && !ok(); ) await sleep(200);
  };
  let target = b.target;
  let follow = b.sameServer === "followFirst" && target.kind === "place";
  if (b.sameServer === "pickFirst" && target.kind === "place") {
    await sleep(600);
    const fits = fakeServers(target.placeId).filter((s) => s.playing + b.items.length < s.maxPlayers).sort((x, y) => y.playing - x.playing)[0];
    if (fits) {
      b.jobId = fits.id;
      target = { kind: "server", placeId: target.placeId, jobId: fits.id };
    } else {
      follow = true;
      b.note = "No server had room for everyone, so the rest follow the first account.";
    }
  }
  // Spreading: each account to a different server with a spare seat.
  const spread = !["off", "pickFirst", "followFirst"].includes(b.sameServer) && target.kind === "place"
    ? fakeServers(target.placeId).filter((s) => s.playing + 2 <= s.maxPlayers).map((s) => s.id)
    : null;
  let prev: Instance | null = null;
  for (const item of b.items) {
    if (prev) {
      const p: Instance = prev;
      await until(() => p.state !== "starting" || batchCancel, 30_000);
      await until(() => batchCancel, b.delayMs - 1000 + Math.random() * 2000);
    }
    if (batchCancel) break;
    // ?gate=1: the gate closes after the first account; the rest wait, queued, until it eases
    // (window.__altharborMock.easeGate(), as pressure::admit resumes by itself) or Cancel.
    if (gateClosed && prev) {
      const who = find(item.accountId);
      item.stage = { kind: "queued" };
      const before = b.note;
      const why = rustTr("Only {available} MB of memory available (launches wait below {floor} MB).", { available: 2900, floor: 3072 });
      b.note = rustTr("Launches paused before {name}: {why} They go on by themselves once it eases, or press Cancel batch.", { name: who?.alias || who?.displayName || "", why });
      bulkChanged();
      await until(() => batchCancel || !gateClosed, 3_600_000);
      if (batchCancel) break;
      // As bulk.rs pause_note: the note from before the pause comes back.
      b.note = before;
      bulkChanged();
    }
    item.stage = { kind: "ticket" };
    bulkChanged();
    await sleep(800);
    const a = find(item.accountId);
    if (!a || a.username === "lantern_watch1") {
      if (a) {
        a.status = "invalid";
        changed();
      }
      item.stage = { kind: "failed", message: EXPIRED };
      bulkChanged();
      continue;
    }
    retakeLock();
    const job = spread?.shift();
    const own: LaunchTarget = job && target.kind === "place" ? { kind: "server", placeId: target.placeId, jobId: job } : target;
    const i = track(a.id, 14000 + Math.floor(Math.random() * 9000), own, placeOfTarget(own), a.username === "keelsmith_ko", 0, fpsCap);
    item.instanceId = i.id;
    item.stage = { kind: "starting" };
    bulkChanged();
    if (!prev) {
      const f = favourites.find((x) => x.id === favouriteId);
      if (f) f.lastUsedAt = Date.now();
    }
    if (!prev && follow && target.kind === "place") {
      await until(() => batchCancel || i.jobId !== null || i.state === "exited", 10_000);
      if (batchCancel) break;
      if (i.jobId) {
        b.jobId = i.jobId;
        target = { kind: "server", placeId: target.placeId, jobId: i.jobId };
      } else b.note = "Couldn't read the first account's server, so the rest join the game as given.";
    }
    prev = i;
  }
  // As the backend: a stopped batch is done at once; otherwise it waits for its clients to settle.
  const settling = (s: BulkStage) => s.kind === "ticket" || s.kind === "starting" || s.kind === "joining";
  if (!batchCancel) await until(() => batchCancel || !b.items.some((x) => settling(x.stage)), 120_000);
  if (batchCancel) {
    for (const item of b.items) if (item.stage.kind === "queued" || item.stage.kind === "ticket") item.stage = { kind: "cancelled" };
    b.stopped = "Cancelled";
  }
  b.done = true;
  bulkChanged();
}

function startBatch(r: BulkRequest) {
  const ids = r.accountIds;
  if (ids.length === 0) return fail("invalid", "Pick at least one account.");
  if (new Set(ids).size !== ids.length) return fail("invalid", "An account is in the list twice.");
  for (const id of ids) {
    const a = find(id);
    if (!a) return fail("notFound", "Not found.");
    if (a.status !== "valid") return fail("invalid", `${a.alias || a.displayName} can't launch: sign in to it again.`);
    const live = instances.some((i) => i.accountId === id && (i.state === "starting" || i.state === "joining" || i.state === "inGame"));
    if (live) return fail("invalid", `${a.alias || a.displayName} is already running. Untick it or close its client first.`);
  }
  if (batch && !batch.done) return fail("refused", "A batch is already running.");
  retakeLock();
  if (ids.length > 1 && !lockHeld) return fail("invalid", multiStatus().message ?? "Turn on multi-instance to launch several accounts.");
  batchCancel = false;
  batch = {
    batchId: crypto.randomUUID(), target: r.target, sameServer: r.sameServer, delayMs: Math.min(60_000, Math.max(2000, r.delayMs)),
    jobId: null, items: ids.map((accountId) => ({ accountId, userId: find(accountId)?.userId ?? 0, stage: { kind: "queued" }, instanceId: null })), stopped: null, done: false, note: null,
  };
  bulkChanged();
  void runBatch(batch, r.favouriteId, r.fpsCap || null);
  return Promise.resolve(batch.batchId);
}

function reauth(password?: string) {
  if (vault.mode === "master" && password !== vault.password) return fail("wrongPassword", "Wrong password.");
  return Promise.resolve();
}

async function handle(cmd: string, args: Args): Promise<unknown> {
  switch (cmd) {
    case "vault_status":
      return { mode: vault.mode, locked: vault.locked, accounts: accounts.length, autoLockMinutes: settings.autoLockMinutes, hasRecovery: !!vault.recovery };
    case "vault_unlock":
      await sleep(450);
      if (args.password !== vault.password) return fail("wrongPassword", "Wrong password.");
      vault.locked = false;
      return null;
    case "vault_lock":
      if (vault.mode === "master") vault.locked = true;
      void emit("vault://locked");
      return null;
    case "vault_set_mode": {
      await sleep(400);
      if (vault.mode === "master" && args.currentPassword !== vault.password) return fail("wrongPassword", "Wrong password.");
      if (args.mode === "master") {
        if (!args.newPassword || args.newPassword.length < 8) return fail("invalid", "Use at least 8 characters.");
        vault.password = args.newPassword;
      } else vault.recovery = "";
      vault.mode = args.mode;
      return null;
    }
    case "vault_recovery_create":
      await sleep(800);
      if (args.currentPassword !== vault.password) return fail("wrongPassword", "Wrong password.");
      return (vault.recovery = fakeRecoveryCode());
    case "vault_recover": {
      await sleep(1200);
      if (!vault.recovery || normalCode(args.code) !== normalCode(vault.recovery)) return fail("wrongPassword", "Wrong password.");
      if (args.newPassword.length < 8) return fail("invalid", "Use at least 8 characters.");
      vault.password = args.newPassword;
      vault.locked = false;
      return (vault.recovery = fakeRecoveryCode());
    }
    case "vault_recovery_save":
    case "vault_recovery_copy":
      if (normalCode(args.code).length !== 9) return fail("invalid", "That isn't a recovery code.");
      return null;
    case "app_activity":
      return null;
    case "splash_done":
      return null;

    case "accounts_list":
      return structuredClone(accounts);
    case "account_add_cookie":
      await sleep(700);
      if (/bad/i.test(args.cookie)) return fail("cookieInvalid", "This cookie is not valid or has expired. Sign in again.");
      return addFake(`pasted_${accounts.length + 1}`);
    case "accounts_import_cookies": {
      const found = [...new Set(String(args.text).match(/_\|WARNING:-DO-NOT-SHARE-THIS\.[^\s"';,:]*/g) ?? [])];
      if (!found.length) return fail("invalid", "No .ROBLOSECURITY cookies found. Each starts with _|WARNING:-DO-NOT-SHARE-THIS.");
      await sleep(400 * found.length);
      const bad = found.filter((c) => /bad/i.test(c)).length;
      found.slice(bad).forEach(() => addFake(`imported_${accounts.length + 1}`));
      return { added: found.length - bad, updated: 0, skipped: 0, failed: bad };
    }
    case "accounts_import_ram":
      await sleep(1200);
      ["ram_alt_1", "ram_alt_2", "ram_alt_3"].forEach(addFake);
      return { added: 3, updated: 1, skipped: 0, failed: 1 };
    case "account_add_login": {
      // As the sign-in window: the user signs in, or closes it (account_login_cancel does too).
      const closed = await new Promise<boolean>((done) => {
        cancelLogin = () => done(true);
        setTimeout(() => done(false), args.username ? 2500 : 3500);
      });
      cancelLogin = null;
      if (closed) return fail("cancelled", "Cancelled.");
      if (/^bad/i.test(args.username ?? "")) return fail("invalid", "Roblox refused this sign-in.");
      return addFake(args.username ?? `fresh_login_${accounts.length + 1}`);
    }
    case "account_login_cancel":
      cancelLogin?.();
      return null;
    case "account_update": {
      const a = find(args.id);
      if (!a) return fail("notFound", "Not found.");
      const p = args.patch;
      if (/["'&|<>^]/.test(p.launchArgs ?? "")) return fail("invalid", "Launch arguments can't contain that character.");
      if (p.fpsCap && p.fpsCap < 5) return fail("invalid", "The FPS cap must be 0 (off) or 5 to 360.");
      const badFlag = Object.keys(p.customFlags ?? {}).find((k) => !/^\w{1,128}$/.test(k));
      if (badFlag !== undefined) return fail("invalid", `"${badFlag}" isn't an FFlag name: use 1 to 128 letters, digits or _.`);
      if (p.main) for (const o of accounts) o.main = false;
      Object.assign(a, p, p.color === undefined ? {} : { color: p.color || null }, p.launchArgs === undefined ? {} : { launchArgs: p.launchArgs.trim() || null }, p.fpsCap === undefined ? {} : { fpsCap: p.fpsCap || null });
      changed();
      return structuredClone(a);
    }
    case "accounts_reorder":
      (args.ids as number[]).forEach((id, i) => {
        const a = find(id);
        if (a) a.sortOrder = i;
      });
      changed();
      return null;
    case "accounts_remove":
      accounts = accounts.filter((a) => !args.ids.includes(a.id));
      // As storage does (accounts_remove): a deleted account leaves every favourite's saved accounts.
      favourites = favourites.map((f) => ({ ...f, accountIds: f.accountIds.filter((id) => !args.ids.includes(id)) }));
      changed();
      return null;
    case "accounts_validate": {
      const ids: number[] = args.ids ?? accounts.map((a) => a.id);
      for (const id of ids) {
        await sleep(250);
        const a = find(id);
        if (a && a.status === "unknown") a.status = "valid";
        if (a) a.statusCheckedAt = Date.now();
      }
      changed();
      return structuredClone(accounts);
    }
    case "accounts_befriend": {
      const n = accounts.filter((a) => args.ids.includes(a.id) && a.status === "valid").length;
      await sleep(400);
      return { added: (n * (n - 1)) / 2, already: 0, failed: 0, challenged: [] };
    }
    case "account_reveal_cookie":
      await reauth(args.password);
      return FAKE_COOKIE;
    case "account_copy_cookie":
      await reauth(args.password);
      return null;
    case "accounts_export_cookies": {
      await reauth(args.password);
      const n = accounts.filter((a) => !args.accountIds || args.accountIds.includes(a.id)).length;
      await sleep(300);
      return { path: "C:\\Users\\you\\AppData\\Roaming\\AltHarbor\\exports\\AltHarbor-cookies-20261104-211500.txt", count: n, skipped: 0, deletesAt: Date.now() + 600_000 };
    }
    case "cookie_export_delete":
      return 1;
    case "cookie_export_reveal":
      return null;

    case "account_info": {
      const a = find(args.id);
      if (!a) return fail("notFound", "Not found.");
      await sleep(args.refresh ? 900 : 600);
      if (args.refresh || !infos.has(a.id)) infos.set(a.id, makeInfo(a));
      return structuredClone(infos.get(a.id));
    }
    case "accounts_headshots":
      await sleep(300);
      return accounts.filter((a) => a.id !== NO_HEADSHOT).map((a) => ({ accountId: a.id, url: headshot(a.userId) }));
    case "accounts_presence":
      await sleep(250);
      return accounts
        .filter((a) => (args.ids as number[]).includes(a.id) && a.status === "valid")
        .map((a) => ({ accountId: a.id, presence: presenceOf(a) }));
    // No native page in a browser preview: Browse's pane stays empty.
    case "browse_open":
      await sleep(300);
      if (!find(args.accountId)) return fail("notFound", "Not found.");
      // As the page reports itself once loaded (Browse's toolbar shows Details on a game's page).
      void emit("browse://page", { accountId: args.accountId, path: args.path });
      return null;
    case "browse_bounds":
    case "browse_nav":
    case "browse_close":
      return null;

    case "target_parse":
      return parseTarget(String(args.input ?? ""));
    case "user_lookup": {
      await sleep(400);
      const name = String(args.name ?? "").trim().replace(/^@/, "");
      if (!name) return fail("invalid", "Type a Roblox username.");
      if (/nobody/i.test(name)) return fail("invalid", `No Roblox user is called "${name}".`);
      const known = [...accounts, ...FRIENDS].find((x) => x.username.toLowerCase() === name.toLowerCase());
      return known
        ? { userId: known.userId, username: known.username, displayName: known.displayName }
        : { userId: 7000000000 + name.length * 7919, username: name, displayName: name.replace(/_/g, " ") };
    }
    case "launch": {
      if (installing) return fail("refused", INSTALLING);
      if (args.fpsCap && args.fpsCap < 5) return fail("invalid", "The FPS cap must be 0 (off) or 5 to 360.");
      if (batch && !batch.done) return fail("refused", "A batch is still running.");
      // As Bulk::rejoin_busy and pressure::refused_message under a closed gate.
      if (preview.get("gate") === "rejoin") return fail("invalid", `A rejoin is waiting for resources: ${GATE_WHY} Launch again once it has gone, or press Stop all.`);
      // As launch_tracked's cooldown: Cancel (launch_cancel) ends the wait.
      const asked = singleCancels;
      for (let waited = 0; waited < 1200 && singleCancels === asked; waited += 100) await sleep(100);
      if (singleCancels !== asked) return fail("cancelled", "Cancelled.");
      if (gateClosed) return fail("invalid", `Not started: ${GATE_WHY} This launch won't retry by itself. Launch again once this eases.`);
      const a = find(args.accountId);
      if (!a) return fail("notFound", "Not found.");
      // As commands::launch_tracked: one live client per account.
      if (instances.some((i) => i.accountId === a.id && ["starting", "joining", "inGame"].includes(i.state)))
        return fail("invalid", `${a.alias || a.displayName} is already running. Close its client first.`);
      if (a.username === "lantern_watch1") {
        a.status = "invalid";
        changed();
        return fail("cookieInvalid", "This cookie is not valid or has expired. Sign in again.");
      }
      const f = favourites.find((x) => x.id === args.favouriteId);
      if (f) f.lastUsedAt = Date.now();
      retakeLock();
      const pid = 14000 + Math.floor(Math.random() * 9000);
      track(a.id, pid, args.target, placeOfTarget(args.target), a.username === "keelsmith_ko", 0, args.fpsCap || null);
      return {
        accountId: a.id, pid, browserTrackerId: Math.floor(Math.random() * 1e12),
        placeId: placeOfTarget(args.target), startedAt: Date.now(), viaBootstrapper: a.username === "keelsmith_ko",
        warning: args.target.kind === "shareLink" && args.target.code.startsWith("0") ? "This share link has expired, so Roblox may refuse the join." : null,
        fpsCap: args.fpsCap || null,
      };
    }
    case "favourites_list":
      return structuredClone(favourites);
    case "favourite_save": {
      const { id, name, target: t, accountIds, inTray } = args.input;
      const old = favourites.find((x) => x.id === id);
      const f: Favourite = old
        ? Object.assign(old, { name, target: t, accountIds, inTray })
        : { id: Math.max(0, ...favourites.map((x) => x.id)) + 1, name, target: t, accountIds, inTray, sortOrder: favourites.length, lastUsedAt: null };
      if (!old) favourites.push(f);
      return structuredClone(f);
    }
    case "favourite_remove":
      favourites = favourites.filter((x) => x.id !== args.id);
      return null;
    case "favourites_reorder":
      (args.ids as number[]).forEach((id, i) => {
        const f = favourites.find((x) => x.id === id);
        if (f) f.sortOrder = i;
      });
      return null;
    case "join_candidates": {
      await sleep(500);
      if (!find(args.accountId)) return fail("notFound", "Not found.");
      const mine = accounts
        .filter((a) => a.id !== args.accountId && a.status === "valid")
        .map((a): JoinCandidate => ({ userId: a.userId, username: a.username, displayName: a.displayName, accountId: a.id, presence: presenceOf(a) }));
      return structuredClone([...FRIENDS, ...mine]);
    }

    case "bulk_launch":
      if (installing) return fail("refused", INSTALLING);
      await sleep(300);
      return startBatch(args.request);
    case "launch_cancel":
      singleCancels++;
      return null;
    case "bulk_cancel":
      if (!batch || batch.batchId !== args.batchId) return fail("notFound", "That batch isn't running.");
      if (!batch.done) batchCancel = true;
      return null;
    case "bulk_current":
      return batch && structuredClone(batch);
    case "servers_list": {
      await sleep(500);
      if (![10, 25, 50, 100].includes(args.limit)) return fail("invalid", "A server page holds 10, 25, 50 or 100 servers.");
      if (args.accountId == null) {
        const wait = guestLimited();
        if (wait) return fail("rateLimited", `Roblox is limiting requests. Try again in ${wait} s.`);
        if (args.order === "recommended" || args.order === "bestLatency") return fail("invalid", SIGNED_IN_ONLY);
      }
      if (args.placeId === 1) return fail("notFound", "Not found.");
      return serverPage(args.placeId, args.order, args.excludeFull, args.limit, args.cursor);
    }
    case "game_info":
      await sleep(400);
      return args.placeId === 1 ? fail("notFound", "Not found.") : fakeGame(args.placeId);
    case "game_stats":
      await sleep(700);
      return fakeStats(args.universeId);
    case "account_value": {
      const a = find(args.id);
      if (!a) return fail("notFound", "Not found.");
      if (args.refresh) {
        await sleep(700 + (a.id % 5) * 250);
        if (a.status !== "valid") return fail("cookieInvalid", "The cookie is no longer valid.");
        holdings.set(a.id, { fetchedAt: Date.now(), items: holdingsOf(a) });
      }
      const h = holdings.get(a.id);
      return h ? valueOf(h) : null;
    }
    case "browse_card":
      return null;
    case "player_stats":
      await sleep(600);
      return args.userId === 1 ? fail("notFound", "Not found.") : fakePlayer(args.userId);
    case "player_value": {
      await sleep(args.refresh ? 1500 : 900);
      if (args.userId === 2) return { private: true, busy: false, value: null };
      const items = LIMITEDS.filter((_, i) => (i + args.userId) % 3 === 0).map(([assetId, name, rap]) => ({ assetId, name, rap, copies: 1 }));
      return { private: false, busy: false, value: valueOf({ fetchedAt: Date.now(), items }) };
    }
    case "games_popular": {
      await sleep(500);
      const games = (names: string[], seed: number) =>
        names.map((name, i) => ({ universeId: seed + i, rootPlaceId: 6201457734 + seed + i, name, playing: 120_000 - i * 9_000 - seed, upVotes: 9_000 - i * 400, downVotes: 600 + i * 90, iconUrl: null }));
      return [
        { id: "top-trending", name: "Top Trending", games: games(["Lantern Reef", "Gullwing Run", "Pet Valley", "Tower Run", "Fruit Seas", "Mine Rush"], 0) },
        { id: "up-and-coming", name: "Up-and-Coming", games: games(["Tiny Kingdoms", "Neon Drift", "Garden Grow"], 100) },
        { id: "top-playing-now", name: "Top Playing Now", games: games(["Steal An Egg", "Brick Battle", "Doors Below", "Speed Simulator"], 200) },
      ];
    }
    case "playtime_list":
      await sleep(300);
      return [
        { accountId: accounts[0].id, placeId: 6201457734, ms: 3 * 3_600_000 + 12 * 60_000, lastPlayed: Date.now() - 20 * 60_000 },
        { accountId: accounts[1].id, placeId: 6201457734, ms: 95 * 60_000, lastPlayed: Date.now() - 3 * 3_600_000 },
        { accountId: accounts[2].id, placeId: 6388120915, ms: 42 * 60_000, lastPlayed: Date.now() - 26 * 3_600_000 },
      ];
    case "target_place": {
      await sleep(300);
      const t: LaunchTarget = args.target;
      if ("placeId" in t) return t.placeId;
      if (t.kind === "universe") return 6201457734;
      if (t.kind === "followUser") return fail("invalid", "That link doesn't lead to a game.");
      if (!args.accountId) return fail("invalid", "Pick an account first: share links open as an account.");
      return 6201457734;
    }
    case "private_servers_list": {
      await sleep(500);
      const a = find(args.accountId);
      if (!a) return fail("notFound", "Not found.");
      if (a.status !== "valid") return fail("cookieInvalid", EXPIRED);
      if (args.placeId === 1) return fail("notFound", "Not found.");
      return privatePage(args.placeId, a);
    }
    case "private_server_get": {
      await sleep(400);
      const s = ownedVip(args.accountId, args.vipServerId);
      return s instanceof Promise ? s : structuredClone(s);
    }
    case "private_server_update": {
      await sleep(500);
      const s = ownedVip(args.accountId, args.vipServerId);
      if (s instanceof Promise) return s;
      const p: PrivateServerPatch = args.patch;
      if (p.name != null && !p.name.trim()) return fail("invalid", NO_NAME);
      if (p.name != null) s.name = p.name.trim();
      if (p.active != null) s.active = p.active;
      if (p.friendsAllowed != null) s.friendsAllowed = p.friendsAllowed;
      const allowed = new Set(s.allowedUsers.map((u) => u.userId));
      for (const userId of p.usersToAdd ?? []) {
        const known = accounts.find((x) => x.userId === userId);
        if (known && !allowed.has(userId)) s.allowedUsers.push({ userId, username: known.username, displayName: known.displayName });
      }
      s.allowedUsers = s.allowedUsers.filter((u) => !p.usersToRemove?.includes(u.userId));
      return structuredClone(s);
    }
    case "private_server_renew": {
      await sleep(500);
      const s = ownedVip(args.accountId, args.vipServerId);
      if (s instanceof Promise) return s;
      s.renews = args.on;
      return structuredClone(s);
    }
    case "private_server_buy": {
      await sleep(800);
      const b: PrivateServerBuy = args.buy;
      const a = find(b.accountId);
      if (!a) return fail("notFound", "Not found.");
      if (a.status !== "valid") return fail("cookieInvalid", EXPIRED);
      if (!b.name.trim()) return fail("invalid", NO_NAME);
      // The real API refuses a wrong price and charges nothing; the mock's servers cost 100.
      if (b.expectedPrice !== 100) return fail("invalid", "Roblox refused the purchase and charged nothing: check the price on the game's page.");
      if (boughtKeys.has(b.idempotencyKey)) return null;
      boughtKeys.add(b.idempotencyKey);
      const vipServerId = 80000 + bought.length;
      vipFor(vipServerId, b.name.trim(), a.username).settings.renews = true;
      bought.push({ vipServerId, ownerName: a.username });
      return null;
    }

    case "groups_list":
      return structuredClone(groups);
    case "group_save": {
      const { id, name, color } = args.input;
      const g = id ? groups.find((x) => x.id === id) : undefined;
      if (g) Object.assign(g, { name, color: color ?? g.color });
      const out = g ?? { id: Math.max(0, ...groups.map((x) => x.id)) + 1, name, color: color ?? null, sortOrder: groups.length };
      if (!g) groups.push(out);
      changed();
      return structuredClone(out);
    }
    case "group_remove":
      groups.splice(groups.findIndex((g) => g.id === args.id), 1);
      accounts.forEach((a) => (a.groupIds = a.groupIds.filter((g) => g !== args.id)));
      changed();
      return null;

    case "backup_export":
      await sleep(600);
      return accounts.length;
    case "backup_import":
      await sleep(800);
      if (args.password !== "password") return fail("wrongPassword", "Wrong password.");
      return { added: 2, updated: args.onConflict === "replace" ? 7 : 0, skipped: args.onConflict === "skip" ? 7 : 0, failed: 0 };

    case "instances_list":
      // ?instances=slow (Home's loading state), =fail (its error state) or =drop (reads work, then fail
      // from 8 s after start: a failed refresh with a list already shown).
      if (preview.get("instances") === "slow") await sleep(2500);
      if (preview.get("instances") === "fail") return fail("internal", "Couldn't read the running clients.");
      if (preview.get("instances") === "drop" && performance.now() > 8000) return fail("internal", "Couldn't read the running clients.");
      return structuredClone(instances);
    case "instance_close":
      await sleep(600);
      endInstance(args.id, "Closed");
      return null;
    case "instance_move": {
      // As commands::instance_move: close the playing client, then launch again.
      const i = instances.find((x) => x.id === args.id);
      if (!i) return fail("notFound", "Not found.");
      await sleep(600);
      endInstance(i.id, "Closed");
      return handle("launch", { accountId: i.accountId, target: args.target, favouriteId: args.favouriteId, fpsCap: args.fpsCap });
    }
    case "instances_close_all":
      await sleep(900);
      instances.forEach((i) => endInstance(i.id, "Closed"));
      return null;
    case "instance_set_limits": {
      const i = instances.find((x) => x.id === args.id && x.state !== "exited");
      if (!i) return fail("notFound", "Not found.");
      if (args.limits.affinity === 0) return fail("invalid", "Pick at least one CPU core.");
      i.limits = args.limits;
      instancesChanged();
      return null;
    }
    case "instance_set_anti_afk": {
      const i = instances.find((x) => x.id === args.id && x.state !== "exited");
      if (!i) return fail("notFound", "Not found.");
      i.antiAfk = args.enabled;
      instancesChanged();
      return null;
    }
    case "instance_trim":
      await sleep(300);
      return instances.some((x) => x.id === args.id && x.state !== "exited") ? [840, 210] : fail("notFound", "Not found.");
    case "afk_status":
      return afkStatus();
    case "keep_awake_status":
      return keepAwakeStatus();
    case "afk_start":
      if (!afkClients().length) return fail("invalid", "Turn on Use AFK for an account that is in a game, then start.");
      if (!afk.running) {
        afk.running = true;
        afk.nextAt = Date.now() + settings.antiAfk.intervalMin * 60_000;
      }
      afkChanged();
      return afkStatus();
    case "afk_stop":
      afk.running = false;
      afk.nextAt = null;
      afkChanged();
      return afkStatus();
    case "afk_set_account": {
      const a = find(args.accountId);
      if (!a) return fail("notFound", "Not found.");
      settings.antiAfk.userIds = settings.antiAfk.userIds.filter((u) => u !== a.userId).concat(args.on ? [a.userId] : []);
      afk.issues.delete(a.id);
      if (afk.running) afk.nextAt = Date.now() + settings.antiAfk.intervalMin * 60_000;
      afkChanged();
      return afkStatus();
    }
    case "instance_thumbnail": {
      const i = instances.find((x) => x.id === args.id);
      if (!i) return fail("notFound", "Not found.");
      if (i.state === "exited" || i.state === "starting") return thumbReply(i, 2, args.known);
      const forced = previewForced.get(i.id);
      if (forced === "pending" || forced === "unsupported") return thumbReply(i, forced === "pending" ? 3 : 4, args.known);
      if (forced === "minimized") return thumbReply(i, 1, args.known, shots.get(i.id));
      if (forced !== "stale") shots.set(i.id, fakeShot(i, Math.min(args.maxW, i.micro ? 320 : 800)));
      return thumbReply(i, 0, args.known, shots.get(i.id));
    }
    case "instance_show": {
      const i = instances.find((x) => x.id === args.id && x.state !== "exited");
      if (!i) return fail("notFound", "Not found.");
      if (args.what === "minimize") ghosts.add(i.id); else ghosts.delete(i.id);
      return null;
    }
    case "instances_show_all":
      if (args.what === "focus") return fail("invalid", "Only one client can be in front.");
      for (const i of instances) if (args.what === "minimize") ghosts.add(i.id); else ghosts.delete(i.id);
      return null;
    case "instance_micro": {
      const i = instances.find((x) => x.id === args.id && x.state !== "exited");
      if (!i) return fail("notFound", "Not found.");
      if (i.state === "starting") return fail("invalid", "That client hasn't started yet, or has closed.");
      i.micro = args.on;
      instancesChanged();
      return args.on ? (args.size ?? [settings.microWidth, settings.microHeight]) : [800, 600];
    }
    case "layout_preview_stop":
      return null;
    case "layout_preview":
      // A browser has no screen to draw on; the real preview opens a window over the monitor.
      if (settings.windowLayout === "off") return fail("invalid", "Pick Fit or Tiny to see where the windows go.");
      return null;
    case "instances_tile": {
      const shown = instances.filter((i) => i.state !== "exited" && i.state !== "starting" && !ghosts.has(i.id));
      if (args.micro) shown.forEach((i) => { i.micro = true; });
      instancesChanged();
      return shown.length;
    }
    case "instances_metrics":
      return fakeMetrics();
    case "system_usage": {
      const m = fakeMetrics();
      return { cpuPct: Math.min(100, 12 + m.reduce((n, x) => n + (x.cpuPct ?? 0), 0)), memUsedMb: 7000 + m.reduce((n, x) => n + x.privateMb, 0), memTotalMb: 32_768 };
    }
    case "instance_stop_relaunch": {
      const i = instances.find((x) => x.id === args.id);
      if (i) {
        i.relaunching = false;
        i.relaunchProblem = null;
      }
      instancesChanged();
      return null;
    }
    case "instances_retry_relaunch":
      for (const i of instances.filter((x) => x.relaunching)) {
        i.relaunching = false;
        i.relaunchProblem = null;
        i.state = "joining";
        setTimeout(() => {
          i.state = "inGame";
          instancesChanged();
        }, 2000);
      }
      instancesChanged();
      return null;
    case "mock_trouble": {
      const i = instances.find((x) => x.state === "inGame");
      if (i) {
        i.state = "disconnected";
        i.relaunching = true;
        i.relaunchProblem = "Couldn't reach Roblox. Check your connection and try again.";
        instancesChanged();
      }
      return null;
    }
    case "bandwidth_status":
      if (preview.get("bandwidth") === "error") return fail("internal", "Windows didn't say which QoS policies are set.");
      return { kbps: settings.bandwidthKbps, active: settings.bandwidthKbps > 0 && bandwidthActive };
    case "bandwidth_apply":
      await sleep(1500);
      if (args.kbps !== 0 && (args.kbps < 64 || args.kbps > 10_000_000)) return fail("invalid", "The bandwidth limit must be 0 (none) or 64 to 10000000 kbit/s.");
      if (args.kbps === 1234) return fail("invalid", "The bandwidth limit needs admin rights; the prompt was declined.");
      settings.bandwidthKbps = args.kbps;
      bandwidthActive = true;
      return { kbps: settings.bandwidthKbps, active: args.kbps > 0 };
    case "instances_clear_ended":
      instances = instances.filter((i) => i.state !== "exited");
      instancesChanged();
      return null;
    case "multi_instance_status":
      retakeLock();
      return multiStatus();
    case "multi_instance_set":
      settings.multiInstance = args.enabled;
      if (args.enabled) retakeLock();
      else lockHeld = false;
      return multiStatus();
    case "multi_instance_take_over":
      await sleep(600);
      if (!settings.multiInstance) return fail("invalid", "Turn on multi-instance first.");
      strangerRunning = false;
      eventHolder = null;
      lockHeld = true;
      return multiStatus();
    case "roblox_close_all":
      await sleep(1200);
      strangerRunning = false;
      instances.forEach((i) => endInstance(i.id, "Closed"));
      retakeLock();
      return multiStatus();
    case "panic_kill":
      await sleep(300);
      if (batch && !batch.done) batchCancel = true;
      strangerRunning = false;
      instances.forEach((i) => endInstance(i.id, "Closed"));
      retakeLock();
      return multiStatus();
    case "server_history":
      return args.accountId === 2
        ? [
            { placeId: 1818, jobId: "0d6c3f4e-5b2a-4c1d-9e8f-7a6b5c4d3e2f", private: false, joinedAt: Date.now() - 20 * MIN },
            { placeId: 1818, jobId: "1e7d4f5a-6c3b-4d2e-8f90-8b7c6d5e4f30", private: true, joinedAt: Date.now() - 180 * MIN },
          ]
        : [];
    case "diagnostics_text":
      return "AltHarbor (preview) diagnostics";
    case "debug_copy_text":
      return mockSafeText(args.text);
    case "diagnostics_save":
      return null;
    case "crashes_list":
      return structuredClone(crashes);
    case "crash_open_log":
      return crashes.some((c) => c.id === args.id && c.hasLog) ? null : fail("notFound", "Not found.");

    case "discord_get":
      return discordStatus();
    case "discord_set": {
      await sleep(300);
      const url = String(args.url ?? "").trim();
      if (!url) {
        webhook = null;
        return discordStatus();
      }
      const m = WEBHOOK.exec(url);
      if (!m) return fail("invalid", "Paste a Discord webhook URL: https://discord.com/api/webhooks/<id>/<token>.");
      webhook = { id: m[1], token: m[2] };
      return discordStatus();
    }
    case "discord_test":
      await sleep(700);
      if (!webhook) return fail("invalid", "Set a webhook first.");
      if (webhook.token.includes("deleted")) return fail("invalid", "Discord refused the webhook; it may have been deleted. Paste a new one.");
      return null;
    case "news": {
      await sleep(700);
      const at = (hours: number) => new Date(Date.now() - hours * 3_600_000).toISOString();
      const release = (v: string, hours: number, notes: string) => ({ id: `roalt:${v}`, source: "roalt", title: `AltHarbor ${v}`, summary: notes, url: `https://github.com/Yuno123alt/altharbor-releases/releases/tag/v${v}`, published: at(hours), version: v });
      const forum = (id: number, title: string, hours: number, summary: string) => ({ id: `devforum:${id}`, source: "devforum", title, summary, url: `https://devforum.roblox.com/t/topic/${id}`, published: at(hours), version: null });
      const month = new Date().toISOString().slice(0, 7);
      return {
        items: [
          ...(DEMO ? [] : [release(NEXT_VERSION, 3, "## New\n- **A redesigned app**: the island, client cards, Home tabs and a searchable Settings.\n- Export cookies from Accounts.\n- Private servers: change their settings, or buy one.\n\n## Fixed\n- Tooltips no longer jump to the corner of the window.\n- Switching to the side layout no longer flashes the tab strip.\n- The Performance icon sits centred.\n\nNo Authenticode signature yet.")]),
          forum(9001, "Studio MCP Server Updates: Open Cloud Access in Your MCP Client", 5, "Key Takeaways MCP now has full access to Open Cloud; connected agents can help you manage your game beyond building…"),
          forum(9002, "PlayerCharacterDestroyBehavior Will Be Default on November 11", 9, "Hi Creators, What’s Changing We introduced PlayerCharacterDestroyBehavior as an opt-in property almost three years ago…"),
          forum(9003, "Release Notes for 745", 200, ""),
          release(APP_VERSION, 72, "## Fixes\n- **Anti-AFK now really keeps clients online.**"),
          { id: `newsroom:${month}/the-hollow`, source: "newsroom", title: "The Hollow: New Platform-Wide Survival Event for Halloween", summary: "", url: "https://about.roblox.com/newsroom", published: month, version: null },
        ],
        failed: [],
      };
    }
    case "online_ping":
      return !DEMO && settings.onlineCount ? { online: 1284, playing: 5120 } : null;
    case "update_ui_mounted":
      return null;
    case "self_update_status":
      return { current: APP_VERSION, available: appUpdate };
    case "self_update_check": {
      const keep = updateState.state === "ready" || updateState.state === "available" ? updateState : null;
      if (!keep) setUpdate({ state: "checking" });
      await sleep(800);
      const outcome = offerParams.get("check");
      if (outcome === "fail") {
        setUpdate({ state: "failed", why: "No AltHarbor release was found, or the update token can't see the releases repository." });
        return fail("invalid", "No AltHarbor release was found, or the update token can't see the releases repository.");
      }
      appUpdate = DEMO || outcome === "current" ? null : NEXT_VERSION;
      if (keep?.state === "ready") setUpdate(keep);
      else if (appUpdate) setUpdate({ state: "available", version: appUpdate, notes: UPDATE_NOTES, size: UPDATE_SIZE });
      else setUpdate({ state: "upToDate" });
      return { current: APP_VERSION, available: appUpdate };
    }
    case "self_update_state":
      return updateState;
    case "self_update_download": {
      if (updateState.state !== "available") return fail("invalid", "Check for updates first.");
      const v = updateState.version;
      let done = 0;
      setUpdate({ state: "downloading", version: v, done, total: UPDATE_SIZE });
      clearInterval(downloadTimer);
      downloadTimer = window.setInterval(() => {
        done = Math.min(UPDATE_SIZE, done + UPDATE_SIZE / 25);
        if (done < UPDATE_SIZE) return setUpdate({ state: "downloading", version: v, done, total: UPDATE_SIZE });
        clearInterval(downloadTimer);
        const robloxClients = instances.filter((i) => i.state !== "exited").length;
        setUpdate({ state: "ready", version: v, notes: UPDATE_NOTES, robloxClients, installOnQuit: settings.selfUpdate && settings.autoInstall });
      }, 200);
      return null;
    }
    case "self_update_cancel":
      if (updateState.state === "downloading") {
        clearInterval(downloadTimer);
        setUpdate({ state: "available", version: updateState.version, notes: UPDATE_NOTES, size: UPDATE_SIZE });
      }
      return null;
    case "roblox_status_check":
      return { operational: false, overall: "Partial Service Disruption", updated: "2026-12-06T10:00:00.000Z", problems: ["Player > Avatar: Partial Service Disruption"], incidents: ["Avatar loading is slow"], maintenance: [] };
    case "self_update_postpone":
      if (updateState.state === "ready") setUpdate({ ...updateState, installOnQuit: !args.postponed && settings.selfUpdate && settings.autoInstall });
      return null;
    case "self_update_token_set":
    case "self_update_token_clear":
      return null;
    case "self_update_install": {
      if (updateState.state !== "ready") return fail("invalid", "Check for updates first.");
      if (updateState.robloxClients > 0) return fail("wait", `Close the ${updateState.robloxClients} Roblox clients first: AltHarbor never closes them for you.`);
      if (batch && !batch.done) return fail("invalid", "Wait for the running launch, batch or auto-rejoin to finish, then update AltHarbor.");
      setUpdate({ state: "installing", version: updateState.version });
      // The old version quits for the switch; the watchdog starts the new one.
      await sleep(2500);
      location.reload();
      return new Promise(() => {});
    }
    case "roblox_client":
      return { ...robloxClient };
    case "roblox_install": {
      if (installing) return fail("invalid", "Roblox is already being installed.");
      if (instances.some((i) => i.state !== "exited") || strangerRunning) return fail("invalid", "Close every Roblox client first: installing Roblox ends them.");
      installing = true;
      try {
        for (let percent = 0; percent <= 100; percent += 20) {
          void emit("roblox://install", { stage: "downloading", percent });
          await sleep(250);
        }
        void emit("roblox://install", { stage: "verifying" });
        await sleep(500);
        void emit("roblox://install", { stage: "installing" });
        await sleep(1500);
        const latest = robloxClient.latest ?? "version-9ac8595712b447a7";
        robloxClient = { ...robloxClient, path: robloxClient.path?.replace(/version-[0-9a-f]{16}/, latest) ?? null, version: latest, outdated: false };
        void emit("roblox://install", { stage: "done" });
        void emit("roblox://client", robloxClient);
        return { ...robloxClient };
      } finally {
        installing = false;
      }
    }
    case "data_dir_info":
      return { path: "C:\\Users\\you\\AppData\\Local\\AltHarbor", default: true, overridden: false };
    case "data_dir_open":
    case "logs_open":
      return null;
    case "debug_tail":
      return fakeLog.slice(-(args as { lines: number }).lines);
    case "debug_log": {
      const { level, message } = args as { level: string; message: string };
      logLine(({ error: 5, warn: 4, info: 3 } as Record<string, number>)[level] ?? 2, "ui", message);
      return null;
    }
    case "background_set": {
      // A generated picture stands in for the picked file.
      const c = document.createElement("canvas");
      c.width = 640;
      c.height = 400;
      const g = c.getContext("2d")!;
      const grad = g.createLinearGradient(0, 0, 640, 400);
      grad.addColorStop(0, "#2a1a5e");
      grad.addColorStop(0.5, "#c2416b");
      grad.addColorStop(1, "#f6a65a");
      g.fillStyle = grad;
      g.fillRect(0, 0, 640, 400);
      background = await new Promise<Blob>((ok) => c.toBlob((b) => ok(b!), "image/png")).then((b) => b.arrayBuffer());
      return null;
    }
    case "background_clear":
      background = new ArrayBuffer(0);
      return null;
    case "background_get":
      return background;
    case "browser_data_reset":
      await sleep(300);
      return true;
    case "logs_clean":
      await sleep(400);
      return { files: 7, bytes: 183_500_800 };
    case "shutdown_schedule": {
      const secs = args.inSecs ?? Math.ceil((args.atMs - Date.now()) / 1000);
      if (!(secs >= 60 && secs <= 7 * 24 * 3600)) return fail("invalid", "The shutdown must be 1 minute to 7 days from now.");
      shutdownAt = Date.now() + secs * 1000;
      return shutdownAt;
    }
    case "shutdown_cancel":
      shutdownAt = null;
      return null;
    case "shutdown_status":
      return shutdownAt;
    case "network_status":
      return { public: publicNetwork };
    case "data_dir_move":
      await sleep(1200);
      if (batch && !batch.done) return fail("invalid", MOVE_BUSY);
      if (/bad/i.test(args.path)) return fail("invalid", "That folder already has a AltHarbor database. Pick another one.");
      location.reload();
      return new Promise(() => {});

    case "settings_get":
      return { ...settings };
    case "settings_set":
      if (/["'&|<>^]/.test(args.patch.launchArgs ?? "")) return fail("invalid", "Launch arguments can't contain that character.");
      if (args.patch.memRestartMb && args.patch.memRestartMb < 512) return fail("invalid", "The memory limit must be 0 (off) or 512 to 65 536 MB.");
      if (args.patch.fpsCap && args.patch.fpsCap < 5) return fail("invalid", "The FPS cap must be 0 (off) or 5 to 360.");

      if (args.patch.antiAfk) queueMicrotask(() => { if (afk.running) afk.nextAt = Date.now() + settings.antiAfk.intervalMin * 60_000; afkChanged(); });
      if (args.patch.antiAfk && (args.patch.antiAfk.intervalMin < 1 || args.patch.antiAfk.intervalMin > 19))
        return fail("invalid", "Anti-AFK must press a key every 1 to 19 minutes.");
      if (args.patch.discord && args.patch.discord.statusEveryMin !== 0 && (args.patch.discord.statusEveryMin < 5 || args.patch.discord.statusEveryMin > 1440))
        return fail("invalid", "The status summary must be off (0) or every 5 minutes to 24 hours.");
      if (args.patch.panicHotkey && !/^((ctrl|shift|alt|super)\+)*[^+]+$/i.test(args.patch.panicHotkey))
        return fail("invalid", `"${args.patch.panicHotkey}" isn't a key combination, like Ctrl+Shift+F12.`);
      if (args.patch.selfUpdate === false && settings.selfUpdate) {
        appUpdate = null;
        void emit("app://update", { current: APP_VERSION, available: null });
      }
      settings = { ...settings, ...args.patch };
      return { ...settings };

    case "performance_profile":
      return perfProfile(args.previewFps);
    case "performance_export":
      lastProfile = perfProfile(args.previewFps);
      return null;
    case "performance_read":
    case "performance_parse": {
      const r = perfParse(cmd === "performance_parse" ? args.text : lastProfile ?? perfProfile(15));
      return typeof r === "string" ? fail("invalid", r) : r;
    }
    // AltHarbor Lab (dev mock only: canned numbers, nothing measured).
    case "resources_status": {
      const g = (n: number, ws: number, cpu: number) => ({ processes: n, privateWorkingSetMb: ws * 0.6, workingSetMb: ws, privateBytesMb: ws * 0.9, cpuPct: cpu });
      // ?gate=1 (or rejoin): held by the memory reserve; ?gate=commit: by commit charge (97 % over 90 %).
      const commit = preview.get("gate") === "commit";
      const memory = gateClosed || preview.get("gate") === "rejoin";
      const sample = { atMs: Date.now(), system: { availableMb: memory ? 2900 : 18_200, totalMb: 32_412, commitUsedMb: commit ? 36_200 : 17_900, commitLimitMb: 37_300, cpuPct: 23.4, pagesInPerS: 12 },
        manager: { main: g(1, 64, 0.3), webview: g(6, 310, 0.8) }, clients: { clients: 2, privateWorkingSetMb: 1300, workingSetMb: 1900, privateBytesMb: 2400, cpuPct: 14.2 }, loopLagMs: 3, gated: memory || commit };
      return { latest: sample, gate: memory ? GATE_WHY : commit ? "Commit charge at 97 % of the limit (36200 of 37300 MB; launches wait above 90 %)." : null,
        gateLimit: memory ? "memory" : commit ? "commit" : null, policy: { minAvailableMb: 3072, maxCommitPct: 90, maxCpuPct: 92, maxPagesInPerS: 2000, sustainSamples: 3, clearSamples: 3, headroomMb: 4096 },
        advice: { running: 2, perClientWorkingSetMb: 950, perClientPrivateBytesMb: 1200, perClientCpuPct: 7.1, moreByMemory: 10, moreByCommit: 15, moreByCpu: 9, suggestedTotal: 11, limitedBy: "CPU" },
        history: [sample] };
    }
    case "resources_policy_set":
      return fail("invalid", "Mock: policy not saved.");
    case "signup_suggest":
      return ["harborfox_27", "harborfox81", "HarborFox_x4", "harborfox305"];
    case "signup_status":
      return signupStatus();
    case "signup_draft":
      signup = { ...signup, phase: "details", username: args.username, birthday: args.birthday, hasPassword: true, saved: null };
      return signupStatus();
    case "signup_new_password":
      return signupStatus();
    case "signup_password":
      return "Fake-Pa55word-Only!x";
    case "signup_check_name": {
      await sleep(400);
      const n = String(args.username).toLowerCase();
      if (!/^(?=.{3,20}$)[a-z0-9]+(_[a-z0-9]+)?$/.test(n)) return { kind: "invalid" };
      if (n === "harborfox") return { kind: "taken" };
      if (n === "slowfox") return { kind: "rateLimited", seconds: 40 };
      return { kind: "notFound" };
    }
    case "signup_start":
      signup = { ...signup, phase: "waiting", waitingSince: Date.now() - 3 * 60_000 };
      void emit("signup://status", signupStatus());
      return new Promise(() => {}); // the fake window never closes by itself
    case "signup_show_window":
      return null;
    case "signup_fill_report": {
      // ?fill=partial / ?fill=none: what Roblox's page "filled" in the preview (counts only).
      const f = preview.get("fill");
      return f === "none" ? null : { total: 5, found: 5, filled: f === "partial" ? 3 : 5, kept: 0 };
    }
    case "signup_cancel":
      signup = args.keepDraft ? { ...signup, phase: "details", identity: null, stop: null, stopDetail: null, saved: null } : { ...SIGNUP_EMPTY };
      return signupStatus();
    case "signup_commit":
      await sleep(600);
      // ?signup=E-fail: the vault "fails" once, the signup stays for another try.
      if (preview.get("signup") === "E-fail" && !signupFailedOnce) {
        signupFailedOnce = true;
        return fail("storage", "Mock: the vault couldn't save it. Nothing was stored; try again.");
      }
      signup = { ...signup, phase: "saved", saved: { accountId: 1, username: signup.identity?.username ?? "" }, identity: null, username: "", birthday: null, hasPassword: false };
      void emit("signup://status", signupStatus());
      return accounts[0];
    case "bench_status":
      return null;
    case "bench_start":
      return fail("invalid", "Mock: no real clients outside Tauri.");
    case "performance_benchmark": {
      // A canned Tight result (the real one takes ~22 s); planning for 13 clients fails.
      await sleep(2000);
      if (args.target === 13) return fail("internal", "Windows stopped answering about the clients' memory. Try again.");
      const n = args.target ?? 5;
      return {
        bench: { cores: 8, ramMb: 16_384, clients: 5, background: 4, perMb: 1400, peakPrivateMb: 1900, perCores: 0.6, freeCores: 1.2, underLimits: false, otherMb: 3000, otherCores: 0.6, gpuPeak: 42, caps: "unknown", memRestarts: 0, longCrashes: 0 },
        advice: {
          n, tier: "tight", ramRatio: 0.61, cpuRatio: 0.45, room: 7,
          suggestions: [
            { id: "fpsCap", params: { fps: 20 }, profile: { fpsCap: 20 } },
            { id: "minimizeOnLaunch", params: { n }, profile: { minimizeOnLaunch: true } },
            { id: "muteOnLaunch", params: { n }, profile: { muteOnLaunch: true } },
            { id: "adaptive", params: { cap: 25 }, profile: { adaptive: { enabled: true, background: { cpuCap: 25, eco: true, trimEveryMin: null, affinity: null } } } },
            { id: "trimEveryMin", params: { min: 30 }, profile: { trimEveryMin: 30 } },
            { id: "previewFps", params: { fps: 15 }, profile: { previewFps: 15 } },
          ],
        },
      };
    }

    case "plugin:dialog|save":
      return `C:\\Users\\you\\Documents\\${args.options?.defaultPath ?? "backup.roalt"}`;
    case "plugin:dialog|open":
      return args.options?.directory ? "D:\\AltHarbor data" : "C:\\Users\\you\\Documents\\AltHarbor-backup-2026-10-01.roalt";
    case "plugin:window|is_maximized":
      return false;
    default:
      // Window controls, opener and clipboard calls do nothing in the preview.
      if (!/^plugin:(window|opener|clipboard-manager)\|/.test(cmd)) console.warn("[mock ipc] unhandled", cmd);
      return null;
  }
}

// Preview switches, for states that are slow or awkward to reach by hand:
//   ?locked=1  vault locked at start      ?public=1   on a Public network with the guard on
//   ?norecovery=1  no recovery code set
//   ?theme=light|dark|system  ?lang=ar  ?accent=c6f432  ?layout=side
//   ?accounts=200  that many more accounts (long-list checks)
//   ?scenario=busy  three clients start, then a batch of three ("Watch 1" fails in it)
//   ?scenario=recovery  a paused batch on show in Sessions: one in game, two waiting, three failed (signed out,
//     no longer stored, and two with planted fictional private values in their reasons); Cancel batch cancels the waiting
//   ?bandwidth=lapsed  a limit Windows has dropped (it restarted)   ?bandwidth=error  its status can't be read
//   ?instances=slow  Home's client list comes late   ?instances=fail  it can't be read
//   (?splash=1 replays the splash: Splash.tsx; ?rm=1 reduces motion: ui/motion/reduced.ts)
const preview = new URLSearchParams(location.search);
let publicNetwork = false;
if (preview.has("locked")) vault.locked = true;
if (preview.has("norecovery")) vault.recovery = "";
if (preview.has("public")) {
  publicNetwork = true;
  settings.allowPublicNetworks = false;
}
const themeArg = preview.get("theme");
if (themeArg === "light" || themeArg === "dark" || themeArg === "system") settings.theme = themeArg;
if (preview.get("lang")) settings.language = preview.get("lang")!;
const accentArg = preview.get("accent")?.replace(/^#/, "");
if (accentArg && /^[0-9a-f]{6}$/i.test(accentArg)) settings.accent = `#${accentArg.toLowerCase()}`;
if (preview.get("layout") === "side") settings.tabLayout = "side";
if (preview.get("bandwidth") === "lapsed") settings.bandwidthKbps = 2500;
// ?profiles=demo: launch profiles to review: a destination-only favourite, and one whose saved accounts
// include a signed-out one (Watch 2) and one asked to verify (Purser).
if (preview.get("profiles") === "demo") {
  favourites.push(
    { id: 11, name: "Gullwing Run, anyone", target: { kind: "place", placeId: 6388120915, launchData: null }, accountIds: [], inTray: false, sortOrder: 4, lastUsedAt: null },
    { id: 12, name: "Night watch", target: { kind: "privateLink", placeId: 6201457734, linkCode: "48213977405126993018241" }, accountIds: [5, 6, 4], inTray: false, sortOrder: 5, lastUsedAt: null },
  );
}
// ?accounts=none: an empty vault (the first-run Overview).
if (preview.get("accounts") === "none") accounts.length = 0;
const extra = Math.min(5000, Number(preview.get("accounts")) || 0);
for (let n = 0; n < extra; n++) {
  const id = accounts.length + 1;
  accounts.push({ ...accounts[1], id, userId: 7_000_000_000 + n, username: `bulk_alt_${n + 1}`, displayName: `Bulk ${n + 1}`, alias: "", sortOrder: id, main: false, favourite: false, fpsCap: null, groupIds: n % 3 ? [3] : [] });
}
// ?gate=rejoin: a rejoin waits for resources (its toast, as instances::rejoin sends it).
if (preview.get("gate") === "rejoin") setTimeout(() => void emit("app://notice", { error: false, message: `Deck 2's rejoin waits for resources: ${GATE_WHY}` }), 2500);

if (preview.get("awake") && preview.get("awake") !== "off") settings.keepAwake = true;
// Use AFK on for the first two fictional accounts; ?afk=running / ?afk=issues (see the AFK block above).
settings.antiAfk.userIds = accounts.slice(0, 2).map((a) => a.userId);
if (preview.get("afk")) {
  // The switched-on fictional accounts get clients in a game, so the running page has something to act on.
  lockHeld = true;
  const on = preview.get("afk") === "issues" ? 4 : 2;
  accounts.slice(0, on).forEach((a, n) => track(a.id, 9100 + n, { kind: "place", placeId: 1818, launchData: null }, 1818, false));
  setTimeout(() => {
    afk.running = true;
    afk.nextAt = Date.now() + 9 * 60_000 + 42_000;
    if (preview.get("afk") === "issues") {
      settings.antiAfk.userIds = accounts.slice(0, 4).map((a) => a.userId);
      afk.issues.set(accounts[1].id, ["waitingForYou", null]);
      afk.issues.set(accounts[3].id, ["failed", "Minimized, so skipped"]);
      afk.recent = [
        { atMs: Date.now() - 60_000, accountId: accounts[3].id, ok: false, note: "Minimized, so skipped" },
        { atMs: Date.now() - 62_000, accountId: accounts[0].id, ok: true, note: "Zoom nudge sent" },
        { atMs: Date.now() - 15 * 60_000, accountId: accounts[1].id, ok: false, note: "You used the PC: the rest of the action was left out" },
      ];
    }
    afkChanged();
  }, 3000);
}

if (preview.get("scenario") === "busy") {
  strangerRunning = false;
  lockHeld = true;
  [1, 2, 7].forEach((id, n) => setTimeout(() => track(id, 9000 + n, { kind: "place", placeId: 1818, launchData: null }, 1818, id === 7), 200 + n * 180));
  setTimeout(() => void startBatch({ accountIds: [3, 5, 8], target: { kind: "place", placeId: 1818, launchData: null }, delayMs: 6000, sameServer: "off", favouriteId: null, fpsCap: null }), 1600);
}

// After mockIPC below is installed: setting it up emits events.
if (preview.get("scenario") === "recovery") setTimeout(() => {
  strangerRunning = false;
  lockHeld = true;
  gateClosed = true;
  const first = track(1, 9300, { kind: "privateLink", placeId: 6201457734, linkCode: "48213977405126993018241" }, 6201457734, false);
  const item = (accountId: number, stage: BulkStage, instanceId: string | null = null) => ({ accountId, userId: find(accountId)?.userId ?? 7_700_000_099, stage, instanceId });
  batch = {
    batchId: crypto.randomUUID(), target: { kind: "privateLink", placeId: 6201457734, linkCode: "48213977405126993018241" }, sameServer: "pickFirst", delayMs: 6000, jobId: null,
    items: [
      item(1, { kind: "starting" }, first.id),
      item(2, { kind: "queued" }),
      item(3, { kind: "queued" }),
      item(6, { kind: "failed", message: EXPIRED }),
      item(99, { kind: "failed", message: "Couldn't start: the account was removed while the batch ran." }),
      item(7, { kind: "failed", message: String.raw`Join refused for Shipwright (@keelsmith_ko); log C:\Users\Mira Okafor\AppData\Local\Roblox\logs\0.log; server 3f2a9c1e-7b4d-4e8a-9c21-5d6e7f8a9b0c via https://www.roblox.com/share?code=PLANTEDcode99&type=Server` }),
      item(8, { kind: "failed", message: "Roblox refused sign-in token PLANTEDtoken123 (.ROBLOSECURITY=_|WARNING:-DO-NOT-SHARE-THIS.--PLANTEDcookie, password hunter2PLANTED)" }),
    ],
    stopped: null, done: false,
    note: rustTr("Launches paused before {name}: {why} They go on by themselves once it eases, or press Cancel batch.", { name: "Deck 1", why: GATE_WHY }),
  };
  bulkChanged();
  void (async () => {
    while (!batchCancel) await sleep(250);
    for (const it of batch!.items) if (it.stage.kind === "queued") it.stage = { kind: "cancelled" };
    batch!.stopped = "Cancelled";
    batch!.done = true;
    bulkChanged();
  })();
}, 0);

mockWindows("main");
mockIPC((cmd, args) => handle(cmd, (args ?? {}) as Args), { shouldMockEvents: true });
