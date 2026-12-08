// Roblox status line (src/features/settings/robloxStatus.ts): what Settings > About shows after Check.
// Pure: no React. Everything listed is Roblox's own wording from its status page.
import assert from "node:assert/strict";
import { statusDetail } from "../src/features/settings/robloxStatus.ts";

const base = { operational: true, overall: "Operational", updated: "2026-12-03T22:40:55.249Z", problems: [], incidents: [], maintenance: [] };
assert.equal(statusDetail(base), "", "all operational: nothing to list");
assert.equal(
  statusDetail({ ...base, operational: false, problems: ["Player > Avatar: Partial Service Disruption"], incidents: ["Avatar loading is slow"], maintenance: ["Database upgrade"] }),
  "Player > Avatar: Partial Service Disruption; Avatar loading is slow; Database upgrade",
  "problems, then incidents, then maintenance",
);
const many = { ...base, operational: false, problems: ["a", "b", "c", "d", "e", "f", "g"] };
assert.equal(statusDetail(many), "a; b; c; d; e (+2)", "five at most, then how many more");
assert.equal(statusDetail({ ...base, incidents: ["x", "x"] }), "x", "the same line is listed once");
console.log("Roblox status checks passed: nothing when up, order, five at most, no repeats.");
