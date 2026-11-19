// End-to-end update test with real AltHarbor release exes in a disposable sandbox:
//   node scripts/e2e/update-e2e.mjs build-check | healthy | locked | hold | fault | quit | crash
//
// Each scenario gets %TEMP%\altharbor-e2e\run-<scenario>: its own LOCALAPPDATA (install folder
// Programs\AltHarbor) and its own data folder (ROALT_DATA_DIR), which also holds the updates folder
// (since 2026-11-17 a test run keeps its updates in its data folder; exes built before that used
// LOCALAPPDATA\AltHarbor\updates, so rebuild both test exes before running). The old exe is copied
// into the sandbox install folder; the new one is signed with a throwaway test key into a release
// folder the old exe's test hook (`--features update-e2e`) verifies and installs. Nothing touches your
// installed app, your vault, Roblox or GitHub. Refuses to run while another AltHarbor runs.
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as R from "../release/release-tool.mjs";
import { readVersionInfo, syntheticExe } from "../release/pe-version.mjs";

const E = join(tmpdir(), "altharbor-e2e");
const ART = join(E, "artifacts");
const EXES = { old: join(ART, "old-0.1.0-e2e.exe"), newProd: join(ART, "new-0.2.0.exe"), newE2e: join(ART, "new-0.2.0-e2e.exe") };
const PORT = 9333;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sha = (p) => createHash("sha256").update(readFileSync(p)).digest("hex");
const log = (...a) => console.log(...a);
let failures = 0;
function check(ok, what) {
  log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) failures++;
  return ok;
}

function ps(cmd) {
  return execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", cmd], { encoding: "utf8" }).trim();
}

/** AltHarbor and watchdog processes: { pid, path, cmd }. */
function procs() {
  const out = ps(`Get-CimInstance Win32_Process -Filter "Name='altharbor.exe' OR Name LIKE 'watchdog-%'" | Select-Object ProcessId,ExecutablePath,CommandLine | ConvertTo-Json -Compress`);
  if (!out) return [];
  const list = [].concat(JSON.parse(out));
  return list.map((p) => ({ pid: p.ProcessId, path: p.ExecutablePath ?? "", cmd: p.CommandLine ?? "" }));
}

function kill(pid) {
  try {
    execFileSync("taskkill.exe", ["/F", "/T", "/PID", String(pid)], { stdio: "ignore" });
  } catch {}
}

/** Asks the process's main window to close (WM_CLOSE), as the user clicking X would. */
function closeWindow(pid) {
  return ps(`(Get-Process -Id ${pid}).CloseMainWindow()`);
}

async function until(what, fn, ms = 60000, step = 250) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for: ${what}`);
    await sleep(step);
  }
}

function sandbox(name) {
  const root = join(E, `run-${name}`);
  for (const p of procs()) if (p.path.toLowerCase().startsWith(root.toLowerCase())) kill(p.pid);
  rmSync(root, { recursive: true, force: true });
  const s = {
    root,
    lad: join(root, "LocalAppData"),
    install: join(root, "LocalAppData", "Programs", "AltHarbor"),
    updates: join(root, "data", "updates"),
    data: join(root, "data"),
    release: join(root, "release"),
  };
  s.exe = join(s.install, "altharbor.exe");
  s.journal = join(s.updates, "journal.json");
  s.logFile = join(s.data, "logs", "altharbor.log");
  mkdirSync(s.install, { recursive: true });
  copyFileSync(EXES.old, s.exe);
  return s;
}

const KEYS = join(E, "keys");
const PASS = "throwaway e2e test passphrase";
function testKey() {
  mkdirSync(KEYS, { recursive: true });
  const path = join(KEYS, `e2e-test-${process.pid}-${Date.now()}.json`);
  const k = R.keygen({ out: path, passphrase: PASS, purpose: "test" });
  return { ...k, ...R.unlockKey(k.path, PASS) };
}

/** Signs `newExe` as release 0.2.0 into the sandbox's release folder (throwaway key). */
function release(s, newExe) {
  const k = testKey();
  const verified = R.signRelease({ exe: newExe, version: "0.2.0", schema: R.sourceSchema(), notes: { added: ["End-to-end test release."] }, key: k.key, keyPurpose: k.purpose, keyIdValue: k.key_id, publicHex: k.public, out: s.release });
  writeFileSync(join(s.release, "public.txt"), k.public);
  writeFileSync(join(s.release, "key_id.txt"), k.key_id);
  rmSync(k.path);
  return verified;
}

function env(s, extra = {}) {
  const e = { ...process.env, LOCALAPPDATA: s.lad, ROALT_DATA_DIR: s.data, ROALT_CDP_PORT: String(PORT), ...extra };
  for (const k of Object.keys(e)) if (e[k] === undefined) delete e[k];
  return e;
}

function start(s, extra = {}) {
  const c = spawn(s.exe, [], { env: env(s, extra), detached: true, stdio: "ignore" });
  c.unref();
  return c.pid;
}

const journal = (s) => (existsSync(s.journal) ? JSON.parse(readFileSync(s.journal, "utf8")) : null);
const logText = (s) => (existsSync(s.logFile) ? readFileSync(s.logFile, "utf8") : "");
const ours = (s) => procs().filter((p) => p.path.toLowerCase().startsWith(s.root.toLowerCase()));
const app = (s) => ours(s).filter((p) => p.path.toLowerCase() === s.exe.toLowerCase());
const watchdogs = (s) => ours(s).filter((p) => p.cmd.includes("--update-watchdog"));

/** Runs JS in the app's page through the DevTools protocol (e2e builds only). */
async function cdp(expression) {
  const pages = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
  const page = pages.find((p) => p.type === "page" && /tauri\.localhost|index\.html/.test(p.url)) ?? pages.find((p) => p.type === "page");
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
  const reply = new Promise((r) => (ws.onmessage = (m) => r(JSON.parse(m.data))));
  ws.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
  const m = await reply;
  ws.close();
  return m.result?.result?.value;
}

const invokeAll = (calls) => `(async () => { const out = {}; for (const [name, cmd, args] of ${JSON.stringify(calls)}) { try { const v = await window.__TAURI_INTERNALS__.invoke(cmd, args); out[name] = { ok: true, v }; } catch (e) { out[name] = { ok: false, e: typeof e === "string" ? e : JSON.stringify(e) }; } } return out; })()`;

function guard() {
  const others = procs().filter((p) => !p.path.toLowerCase().startsWith(E.toLowerCase()));
  if (others.length) throw new Error(`another AltHarbor is running (${others.map((p) => p.path).join(", ")}): not testing (the single-instance lock would reach it)`);
}

function cleanup(s) {
  for (const p of ours(s)) kill(p.pid);
}

/** Starts the old exe with the release ready and waits for the journal to reach a final or `want` phase. */
async function update(s, newExe, extra = {}, want = ["done", "rolled-back"]) {
  release(s, newExe);
  const oldHash = sha(s.exe);
  start(s, { ALTHARBOR_E2E_RELEASE_DIR: s.release, ...extra });
  const j = await until(`journal ${want.join("/")}`, () => {
    const err = join(s.release, "install-error.txt");
    if (existsSync(err)) throw new Error(`install failed: ${readFileSync(err, "utf8")}`);
    const j = journal(s);
    return j && want.includes(j.phase) && j;
  }, 120000);
  return { j, oldHash };
}

const mounted = (s, version, probation) => logText(s).split("\n").filter((l) => l.includes(`ui mounted (version ${version}, probation ${probation})`)).length;

async function normalStartDoesNothing(s, label) {
  for (const p of app(s)) closeWindow(p.pid);
  await until("app closed", () => app(s).length === 0, 30000);
  const before = JSON.stringify(journal(s));
  const hash = sha(s.exe);
  const n = mounted(s, journal(s).phase === "done" ? "0.2.0" : "0.1.0", false);
  start(s);
  await until("normal start mounted", () => mounted(s, journal(s).phase === "done" ? "0.2.0" : "0.1.0", false) > n, 60000);
  check(JSON.stringify(journal(s)) === before && sha(s.exe) === hash && watchdogs(s).length === 0, `${label}: a further normal start changes nothing and starts no watchdog`);
}

/** The update offer in a real 0.1.2 test build (`update-e2e`): a release 0.1.3 signed with a
 * throwaway key sits in a local folder that the app's own check reads instead of GitHub
 * (`ALTHARBOR_E2E_OFFER_DIR`). Nothing is downloaded or installed. */
const OFFER_EXE = join(ART, "offer-0.1.2-e2e.exe");
function offerRelease(s) {
  const k = testKey();
  const exe = join(s.root, "synthetic-0.1.3.exe");
  writeFileSync(exe, syntheticExe({ fixedFile: "0.1.3.0", strings: { ProductName: "AltHarbor", FileDescription: "AltHarbor", ProductVersion: "0.1.3", FileVersion: "0.1.3" } }));
  const notes = { added: ["Simulated release for the update-offer test."], improved: ["Second highlight."] };
  R.signRelease({ exe, version: "0.1.3", schema: R.sourceSchema(), notes, key: k.key, keyPurpose: k.purpose, keyIdValue: k.key_id, publicHex: k.public, out: s.release });
  writeFileSync(join(s.release, "public.txt"), k.public);
  writeFileSync(join(s.release, "key_id.txt"), k.key_id);
  rmSync(k.path);
}
/** The page's view of the offer: dialogs open, the update dialog's geometry, text and focus. */
const offerView = `(() => {
  const d = document.querySelector("dialog.update-dialog[open]");
  const r = d?.getBoundingClientRect();
  return {
    open: [...document.querySelectorAll("dialog[open]")].map((x) => x.className.includes("update-dialog") ? "update" : x.className.includes("whatsnew") ? "whatsnew" : "other"),
    centred: r ? Math.abs(r.left + r.width / 2 - innerWidth / 2) < 3 && Math.abs(r.top + r.height / 2 - innerHeight / 2) < 3 : null,
    backdrop: d ? getComputedStyle(d, "::backdrop").backgroundColor : null,
    pills: d ? [...d.querySelectorAll(".update-pill")].map((p) => p.textContent) : [],
    notes: d ? [...d.querySelectorAll(".whatsnew-list li")].map((li) => li.textContent) : [],
    buttons: d ? [...d.querySelectorAll(".update-foot button")].map((b) => b.textContent.trim()) : [],
    focus: document.activeElement?.textContent?.trim() ?? "",
    chip: document.querySelector(".harbor-status-update")?.textContent ?? null,
    later: localStorage.getItem("altharbor.update.later"),
  };
})()`;
/** Closes What's New and the first-run add-account dialog the way a person would. */
const dismissOthers = `(() => {
  for (const d of document.querySelectorAll("dialog[open]:not(.update-dialog)")) {
    const b = [...d.querySelectorAll("button")].find((x) => /^(Get started|Close)$/.test(x.textContent.trim()) || x.getAttribute("aria-label") === "Close");
    b?.click();
  }
  return document.querySelectorAll("dialog[open]:not(.update-dialog)").length;
})()`;
const clickText = (scope, text) => `(() => { const b = [...document.querySelectorAll(${JSON.stringify(scope)})].find((x) => x.textContent.trim() === ${JSON.stringify(text)}); b?.click(); return !!b; })()`;
/** Counts how often the update dialog opens from now on. */
const countOpens = `(() => { window.__opens = 0; const d = document.querySelector("dialog.update-dialog"); let was = d.open; new MutationObserver(() => { if (d.open && !was) window.__opens++; was = d.open; }).observe(d, { attributes: true, attributeFilter: ["open"] }); return true; })()`;
const stateIs = (want) => `window.__TAURI_INTERNALS__.invoke("self_update_state").then((s) => s.state === ${JSON.stringify(want)})`;

async function offerStart(s) {
  const pid = start(s, { ALTHARBOR_E2E_OFFER_DIR: s.release });
  await until("page reachable", async () => { try { return (await cdp("document.readyState")) === "complete"; } catch { return false; } }, 60000, 500);
  return pid;
}
async function offerStop(s, pid) {
  closeWindow(pid);
  await until("app closed", () => app(s).length === 0, 20000).catch(() => kill(pid));
}

const SCENARIOS = {
  offer: async () => {
    check(existsSync(OFFER_EXE), "offer test exe built");
    const s = sandbox("offer");
    copyFileSync(OFFER_EXE, s.exe);
    offerRelease(s);
    // First start: automatic checks are off by default; switch them on, as you would in Settings.
    let pid = await offerStart(s);
    await until("settings writable", async () => (await cdp(`window.__TAURI_INTERNALS__.invoke("settings_set", { patch: { selfUpdate: true } }).then(() => true, () => false)`)), 30000, 500);
    // What's New is due again at the next start, so both it and the offer want the screen at once.
    await cdp(`(localStorage.removeItem("altharbor.whatsNew.seen"), true)`);
    await offerStop(s, pid);

    // Start-up offer: found after the UI painted, but held behind What's New / first-run dialogs.
    pid = await offerStart(s);
    await until("the start-up check found 0.1.3", async () => cdp(stateIs("available")), 60000, 500);
    // What's New (due again) and the offer both want the screen: never both at once.
    let most = 0;
    let first = null;
    for (let i = 0; i < 16; i++) {
      const o = (await cdp(offerView)).open;
      most = Math.max(most, o.length);
      first ??= o[0] ?? null;
      await sleep(250);
    }
    check(most === 1, `never two dialogs at once (first shown: ${first})`);
    if (first === "update") {
      // The other one waited: closing the offer without Later (Update settings) lets What's New open.
      await cdp(clickText("dialog.update-dialog button", "Update settings"));
      const queued = await until("What's New after the offer", async () => ((await cdp(offerView)).open.includes("whatsnew") ? true : null), 10000, 250).catch(() => false);
      check(queued === true, "What's New was queued behind the offer, not lost");
    }
    await until("other dialogs closed", async () => (await cdp(dismissOthers)) === 0, 15000, 500);
    if (first === "update") {
      // Offered once per run: start again for a clean offer.
      await offerStop(s, pid);
      pid = await offerStart(s);
      await until("found", async () => cdp(stateIs("available")), 60000, 500);
      await until("first-run dialogs gone", async () => (await cdp(dismissOthers)) === 0, 15000, 500);
    }
    let v = await until("the offer opened", async () => { const x = await cdp(offerView); return x.open.includes("update") ? x : null; }, 10000, 250);
    await sleep(600);
    v = await cdp(offerView);
    check(v.open.length === 1 && v.open[0] === "update", "exactly one dialog: the update offer");
    check(v.centred === true, "centred in the window");
    check(!!v.backdrop && v.backdrop !== "rgba(0, 0, 0, 0)" && v.backdrop !== "transparent", `dimmed background (${v.backdrop})`);
    check(v.pills.join(" | ") === "Installed 0.1.2 | Available 0.1.3", `versions shown (${v.pills.join(" | ")})`);
    check(v.notes.length === 2 && v.notes[0].startsWith("Simulated release"), "release highlights shown");
    check(v.buttons.includes("Later") && v.buttons.includes("Download update"), "Download update and Later");
    check(v.focus === "Download update", "focus on Download update");

    // Further checks for the same version (periodic, or another start-up check) open nothing new.
    await cdp(countOpens);
    for (let i = 0; i < 2; i++) await cdp(`window.__TAURI_INTERNALS__.invoke("self_update_check").then(() => 1, () => 0)`);
    await sleep(1500);
    check((await cdp("window.__opens")) === 0 && (await cdp(offerView)).open.length === 1, "repeated checks while it shows: no second dialog, no close and reopen");

    // Later: closes it, remembered for 24 hours, the status bar keeps a reminder; checks don't reopen it.
    await cdp(clickText("dialog.update-dialog .update-foot button", "Later"));
    await sleep(800);
    v = await cdp(offerView);
    const later = JSON.parse(v.later ?? "null");
    check(!v.open.includes("update") && later?.version === "0.1.3" && Math.abs(later.until - Date.now() - 864e5) < 6e4, "Later closes it and remembers 0.1.3 for 24 hours");
    check(v.chip === "Available 0.1.3", `status-bar reminder (${v.chip})`);
    for (let i = 0; i < 2; i++) await cdp(`window.__TAURI_INTERNALS__.invoke("self_update_check").then(() => 1, () => 0)`);
    await sleep(1500);
    check((await cdp("window.__opens")) === 0, "checks after Later don't reopen it");
    await offerStop(s, pid);

    // Restart within the 24 hours: no offer; the reminder stays.
    pid = await offerStart(s);
    await until("found again after restart", async () => cdp(stateIs("available")), 60000, 500);
    await until("first-run dialogs gone", async () => (await cdp(dismissOthers)) === 0, 15000, 500);
    await sleep(4000);
    v = await cdp(offerView);
    check(!v.open.includes("update") && v.chip === "Available 0.1.3", "after a restart within 24 hours: no offer, reminder shown");

    // Check now overrides Later and opens the details at once.
    await cdp(`(location.hash = "", window.dispatchEvent(new Event("hashchange")), true)`);
    const opened = await cdp(`(async () => {
      const go = [...document.querySelectorAll("button")].find((b) => /^Menu/.test(b.textContent.trim())); go?.click();
      await new Promise((r) => setTimeout(r, 500));
      [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "Settings")?.click();
      await new Promise((r) => setTimeout(r, 700));
      [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "About")?.click();
      await new Promise((r) => setTimeout(r, 700));
      const check = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "Check now");
      if (!check) return "no Check now";
      check.focus(); check.click();
      for (let i = 0; i < 40; i++) { await new Promise((r) => setTimeout(r, 250)); if (document.querySelector("dialog.update-dialog[open]")) return "opened"; }
      return "not opened";
    })()`);
    check(opened === "opened", `Check now opens the update details despite Later (${opened})`);
    await cdp(clickText("dialog.update-dialog .update-foot button", "Later"));
    await offerStop(s, pid);

    // After the 24 hours: offered again at start-up.
    pid = await offerStart(s);
    await until("page ready", async () => (await cdp(dismissOthers)) === 0, 15000, 500);
    await cdp(`(() => { const l = JSON.parse(localStorage.getItem("altharbor.update.later")); l.until = Date.now() - 1000; localStorage.setItem("altharbor.update.later", JSON.stringify(l)); return true; })()`);
    await offerStop(s, pid);
    pid = await offerStart(s);
    await until("found", async () => cdp(stateIs("available")), 60000, 500);
    await until("first-run dialogs gone", async () => (await cdp(dismissOthers)) === 0, 15000, 500);
    const again = await until("offered after 24 hours", async () => ((await cdp(offerView)).open.includes("update") ? true : null), 10000, 250).catch(() => false);
    check(again === true, "offered again once the 24 hours have passed");

    // Nothing was downloaded or installed at any point.
    check(!existsSync(join(s.updates, "journal.json")), "no install started (no update journal)");
    check(!existsSync(join(s.updates, "staging")) || readdirSync(join(s.updates, "staging")).length === 0, "nothing downloaded (staging empty)");
    await offerStop(s, pid);
    cleanup(s);
    return "SCENARIO-OK offer";
  },
  "build-check": async () => {
    for (const [name, p] of Object.entries(EXES)) check(existsSync(p), `${name} built`);
    const v = (p) => readVersionInfo(readFileSync(p));
    check(v(EXES.old).strings.ProductVersion === "0.1.0" && v(EXES.old).fileVersion === "0.1.0.0", "old exe says 0.1.0");
    for (const n of ["newProd", "newE2e"]) check(v(EXES[n]).strings.ProductVersion === "0.2.0" && v(EXES[n]).fileVersion === "0.2.0.0" && v(EXES[n]).strings.ProductName === "AltHarbor", `${n} exe says AltHarbor 0.2.0`);
    const s = { release: join(E, "run-build-check", "release") };
    rmSync(join(E, "run-build-check"), { recursive: true, force: true });
    const r = release(s, EXES.newProd);
    check(r.version === "0.2.0" && r.key_purpose === "test", "test release signs and verifies with a throwaway key (release tool)");
    let refused = false;
    try {
      R.signRelease({ exe: EXES.old, version: "0.2.0", schema: R.sourceSchema(), notes: { added: ["x"] }, ...(() => { const k = testKey(); return { key: k.key, keyPurpose: k.purpose, keyIdValue: k.key_id, publicHex: k.public }; })(), out: join(E, "run-build-check", "wrong") });
    } catch (e) {
      refused = /isn't AltHarbor 0\.2\.0/.test(e.message);
    }
    check(refused, "the 0.1.0 exe can't be signed as 0.2.0");
    rmSync(join(E, "run-build-check"), { recursive: true, force: true });
    return "BUILD-CHECK-OK";
  },

  healthy: async () => {
    const s = sandbox("healthy");
    const { j, oldHash } = await update(s, EXES.newProd);
    check(j.phase === "done", `journal done (${j.phase}, ${j.outcome ?? "no outcome"})`);
    check(sha(s.exe) === sha(EXES.newProd) && oldHash === sha(EXES.old), "install folder now holds the new release exe, byte for byte");
    check(!existsSync(s.exe + ".old") && !existsSync(s.exe + ".new"), "no .old or .new left in the install folder");
    check(!existsSync(j.staged), "staged download removed");
    check(existsSync(j.snapshot), "pre-update database snapshot kept");
    const running = await until("new app running", () => app(s)[0], 30000);
    check(running.cmd.includes("--update-probation"), "the running app is the new version started by the watchdog");
    check(!procs().some((p) => p.pid === j.old_pid), "the old process exited");
    await until("watchdog exited", () => watchdogs(s).length === 0, 30000);
    check(true, "the watchdog exited");
    const t = logText(s);
    check(mounted(s, "0.2.0", true) === 1, "the new release build's real UI reported loaded");
    check(t.includes("update: health confirmed by the watchdog"), "health confirmed through the authenticated channel");
    const ui = t.indexOf("ui mounted (version 0.2.0, probation true)");
    const db = t.lastIndexOf("e2e: release 0.2.0 verified and staged");
    check(db > 0 && ui > db, "order: old verified + staged, then new mounted");
    await normalStartDoesNothing(s, "healthy");
    cleanup(s);
    return "SCENARIO-OK healthy";
  },

  locked: async () => {
    const s = sandbox("locked");
    const { j } = await update(s, EXES.newE2e, { ALTHARBOR_E2E_MASTER_PASSWORD: `e2e-${createHash("sha256").update(String(Math.random())).digest("hex").slice(0, 16)}` });
    check(j.phase === "done", `journal done with a master-password vault (${j.phase})`);
    check(logText(s).includes("e2e: vault switched to master-password mode"), "the old version had switched to a master password");
    const st = await until("vault status", async () => (await cdp(invokeAll([["status", "vault_status", {}]])).catch(() => null))?.status, 30000);
    check(st.ok && st.v.locked === true && st.v.mode === "master", `the new version started locked (${JSON.stringify(st)})`);
    cleanup(s);
    return "SCENARIO-OK locked";
  },

  hold: async () => {
    const s = sandbox("hold");
    release(s, EXES.newE2e);
    start(s, { ALTHARBOR_E2E_RELEASE_DIR: s.release, ALTHARBOR_E2E_READY_DELAY_MS: "15000" });
    await until("new version in probation", () => app(s).find((p) => p.cmd.includes("--update-probation")), 90000);
    const probes = [
      ["settings_get", "settings_get", {}],
      ["accounts_list", "accounts_list", {}],
      ["settings_set", "settings_set", { patch: {} }],
      ["account_update", "account_update", { id: 999999, patch: {} }],
      ["launch", "launch", { accountId: 999999, target: { kind: "place", placeId: 1 } }],
      ["bulk_launch", "bulk_launch", { ids: [999999] }],
      ["vault_unlock", "vault_unlock", { password: "x" }],
      ["group_save", "group_save", { group: { name: "x" } }],
    ];
    const r = await until("probe in probation", async () => {
      if (journal(s)?.phase !== "started") return null;
      return await cdp(invokeAll(probes)).catch(() => null);
    }, 30000);
    check(journal(s).phase === "started", "probed while the journal still said started (before confirmation)");
    check(r.settings_get.ok && r.accounts_list.ok, "reads allowed during the hold");
    for (const n of ["settings_set", "account_update", "launch", "bulk_launch", "vault_unlock", "group_save"]) check(!r[n].ok && /finishing an update/.test(r[n].e), `${n} refused by the hold (${r[n].e})`);
    const confirmAt = () => logText(s).indexOf("update: health confirmed by the watchdog");
    check(confirmAt() < 0 && logText(s).includes("e2e: ready delayed"), "probed before confirmation, while ready was delayed");
    await until("confirmed", () => journal(s)?.phase === "done", 60000);
    await until("confirmation logged", () => confirmAt() > 0, 10000);
    const t = logText(s);
    const startProbation = t.indexOf("e2e: ready delayed");
    const bg = "AltHarbor updates: no release channel set up; not checking";
    const bgAfter = t.indexOf(bg, startProbation);
    check(bgAfter > confirmAt(), "background work started only after confirmation");
    const after = await until("probe after", async () => cdp(invokeAll([["settings_set", "settings_set", { patch: {} }]])).catch(() => null), 20000);
    check(after.settings_set.ok, "writes allowed again after confirmation (positive control)");
    cleanup(s);
    return "SCENARIO-OK hold";
  },

  fault: async () => {
    const s = sandbox("fault");
    const { j, oldHash } = await update(s, EXES.newE2e, { ALTHARBOR_E2E_FAULT: "1" });
    check(j.phase === "rolled-back" && /e2e fault/.test(j.outcome ?? ""), `rolled back because of the reported failure (${j.outcome})`);
    check(sha(s.exe) === oldHash, "the old exe is back, byte for byte");
    check(!existsSync(s.exe + ".old") && !existsSync(s.exe + ".new"), "no .old or .new left");
    const t0 = logText(s);
    check(t0.includes("e2e: failing start-up on purpose after migrating"), "the new version migrated, then failed");
    await until("old app restarted and mounted", () => mounted(s, "0.1.0", false) >= 2, 60000);
    const running = app(s)[0];
    check(running && !running.cmd.includes("--update-probation"), "the old app runs again, normally started");
    check(!logText(s).includes("[fatal]") && !/can't open its database/.test(logText(s)), "the old app opened the restored database (a migrated one would be refused)");
    const st = await cdp(invokeAll([["settings_set", "settings_set", { patch: {} }]])).catch((e) => ({ settings_set: { ok: false, e: String(e) } }));
    check(st.settings_set.ok, "the restarted old app has no hold left (a write works)");
    await normalStartDoesNothing(s, "fault");
    cleanup(s);
    return "SCENARIO-OK fault";
  },

  quit: async () => {
    const s = sandbox("quit");
    release(s, EXES.newE2e);
    start(s, { ALTHARBOR_E2E_RELEASE_DIR: s.release, ALTHARBOR_E2E_READY_DELAY_MS: "20000" });
    const p = await until("new version in probation", () => app(s).find((p) => p.cmd.includes("--update-probation")), 90000);
    await until("UI up", async () => (await cdp("1").catch(() => null)) === 1, 30000);
    closeWindow(p.pid);
    const j = await until("pending after quit", () => {
      const j = journal(s);
      return j && j.phase === "started" && j.outcome === "quit-by-user" && watchdogs(s).length === 0 && app(s).length === 0 && j;
    }, 60000);
    check(true, "closing during start-up left the switch pending (started, quit-by-user), watchdog gone");
    check(sha(s.exe) === sha(EXES.newE2e) && existsSync(s.exe + ".old"), "new exe in place, old kept as .old for recovery");
    // Next start: the new exe hands over to the old version's watchdog, which supervises again.
    start(s);
    await until("recovered to done", () => journal(s)?.phase === "done", 120000);
    check(!existsSync(s.exe + ".old"), "recovery confirmed health and cleaned up");
    check(logText(s).split("update: health confirmed by the watchdog").length - 1 === 1, "confirmed once, by the recovery run");
    await normalStartDoesNothing(s, "quit");
    cleanup(s);
    return "SCENARIO-OK quit";
  },

  crash: async () => {
    const s = sandbox("crash");
    release(s, EXES.newE2e);
    const oldHash = sha(s.exe);
    start(s, { ALTHARBOR_E2E_RELEASE_DIR: s.release, ALTHARBOR_E2E_READY_DELAY_MS: "30000" });
    await until("new version in probation", () => app(s).find((p) => p.cmd.includes("--update-probation")), 90000);
    // Power-cut-like: the watchdog and the new app die without a word.
    for (const w of watchdogs(s)) kill(w.pid);
    for (const a of app(s)) kill(a.pid);
    await until("all gone", () => ours(s).length === 0, 20000);
    check(journal(s).phase === "started" && !journal(s).outcome, "left at started with no verdict");
    start(s);
    const j = await until("rolled back by recovery", () => journal(s)?.phase === "rolled-back" && journal(s), 120000);
    check(sha(s.exe) === oldHash && !existsSync(s.exe + ".old"), "recovery put the old exe back");
    await until("old app restarted", () => mounted(s, "0.1.0", false) >= 2, 60000);
    check(!logText(s).includes("[fatal]"), "the old app opened its database");
    check(/interrupted/.test(j.outcome ?? ""), `outcome recorded (${j.outcome})`);
    await normalStartDoesNothing(s, "crash");
    cleanup(s);
    return "SCENARIO-OK crash";
  },
};

const name = process.argv[2];
if (!SCENARIOS[name]) {
  console.error(`usage: update-e2e.mjs ${Object.keys(SCENARIOS).join("|")}`);
  process.exit(2);
}
try {
  if (name !== "build-check") guard();
  const ok = await SCENARIOS[name]();
  if (failures) {
    console.log(`${failures} check(s) failed`);
    process.exit(1);
  }
  console.log(ok);
} catch (e) {
  console.log(`ERROR ${e.message}`);
  for (const p of procs()) if (p.path.toLowerCase().startsWith(E.toLowerCase())) kill(p.pid);
  process.exit(1);
}
