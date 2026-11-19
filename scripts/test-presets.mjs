import assert from "node:assert/strict";
import { ALT_PROFILES, altsWithOwnCap, capsToClear, changedKeys, needsRelaunch } from "../src/features/performance/presetRules.ts";

// The alt presets request an FPS cap and the lowest graphics, and nothing else.
assert.deepEqual(ALT_PROFILES.balancedAlt, { fpsCap: 30, lowGraphics: true });
assert.deepEqual(ALT_PROFILES.lowResourceAlt, { fpsCap: 15, lowGraphics: true });
for (const p of Object.values(ALT_PROFILES)) {
  for (const k of ["minimizeOnLaunch", "tinyOnLaunch", "muteOnLaunch", "adaptive", "fairCap", "autoSpread", "trimEveryMin", "memRestartMb", "memThrottle", "lighterRendering", "renderFlags"]) {
    assert.equal(p[k], undefined, `${k} is left as it is`);
  }
}

// Unrelated preferences are not part of the change.
const settings = { fpsCap: 0, lowGraphics: false, minimizeOnLaunch: true, adaptive: { enabled: true }, muteOnLaunch: true };
assert.deepEqual(changedKeys(ALT_PROFILES.balancedAlt, settings), ["fpsCap", "lowGraphics"]);
assert.deepEqual(changedKeys(ALT_PROFILES.balancedAlt, { ...settings, fpsCap: 30, lowGraphics: true }), []);

// A looser own cap on an alt is cleared; a main (Full quality) account keeps its own.
const main = { id: 1, fpsCap: 60, fullQuality: true };
const alt = { id: 2, fpsCap: 60, fullQuality: false };
const tighter = { id: 3, fpsCap: 10, fullQuality: false };
const free = { id: 4, fpsCap: null, fullQuality: false };
assert.deepEqual(capsToClear(30, [main, alt, tighter, free]).map((a) => a.id), [2]);
assert.deepEqual(capsToClear(0, [main, alt, tighter]).map((a) => a.id), [2, 3], "no cap: every alt's own goes");
assert.deepEqual(capsToClear(undefined, [alt]), [], "a profile without a cap clears nothing");
assert.deepEqual(altsWithOwnCap([main, alt, free]).map((a) => a.id), [2]);

// FPS cap and graphics wait for the next launch; window and CPU changes don't.
for (const k of ["fpsCap", "lowGraphics", "lighterRendering", "renderFlags", "muteOnLaunch", "accountCaps"]) assert.ok(needsRelaunch(k), k);
for (const k of ["adaptive", "fairCap", "minimizeOnLaunch", "tinyOnLaunch", "previewFps"]) assert.ok(!needsRelaunch(k), k);

console.log("Preset checks passed: alt profiles, unrelated preferences, main-account caps, relaunch notes.");
