import assert from "node:assert/strict";
import { holding } from "../src/features/harbor/holding.ts";

const policy = { minAvailableMb: 4096, maxCommitPct: 90, maxCpuPct: 92, maxPagesInPerS: 2000, sustainSamples: 3, clearSamples: 3, headroomMb: 2048 };
const system = { availableMb: 3000, totalMb: 32_000, commitUsedMb: 38_800, commitLimitMb: 40_000, cpuPct: 95, pagesInPerS: 2500 };
const at = (gateLimit, latest = { system }) => holding({ gate: "Launches wait.", gateLimit, latest, policy });

// Each supported limit shows its own reading and its configured limit.
assert.deepEqual(at("memory"), { limit: "memory", now: 3000, max: 4096 });
assert.deepEqual(at("commit"), { limit: "commit", now: 97, max: 90 });
assert.deepEqual(at("cpu"), { limit: "cpu", now: 95, max: 92 });
assert.deepEqual(at("pagesIn"), { limit: "pagesIn", now: 2500, max: 2000 });

// A reading that isn't available is null, the limit still shown.
assert.deepEqual(at("commit", null), { limit: "commit", now: null, max: 90 });
assert.deepEqual(at("cpu", { system: { ...system, cpuPct: null } }), { limit: "cpu", now: null, max: 92 });
assert.deepEqual(at("pagesIn", { system: { ...system, pagesInPerS: null } }), { limit: "pagesIn", now: null, max: 2000 });
assert.equal(at("commit", { system: { ...system, commitLimitMb: 0 } }).now, null, "no commit limit read: no share");

// Launches going on (or resumed): nothing holds them.
assert.equal(holding({ gate: null, gateLimit: null, latest: { system }, policy }), null);
assert.equal(holding({ gate: null, gateLimit: "commit", latest: { system }, policy }), null);

console.log("holding: ok");
