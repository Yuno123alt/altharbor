// When AltHarbor offers its own update in the update dialog (src/features/update/offer.ts).
import assert from "node:assert/strict";
import { decideOffer, LATER_MS, laterFor, parseLater } from "../src/features/update/offer.ts";

const NOW = Date.UTC(2026, 10, 15, 12);
const base = { version: "0.1.1", source: "auto", now: NOW, later: null, offered: new Set(), dialogOpen: false, blocked: false };
const decide = (o) => decideOffer({ ...base, ...o });

// Start-up or periodic check found a verified newer version: offered once.
assert.equal(decide({}), "open");
assert.equal(decide({ version: null }), "skip", "nothing on offer");
assert.equal(decide({ offered: new Set(["0.1.1"]) }), "skip", "already offered this session (no duplicate from the next periodic check)");
assert.equal(decide({ dialogOpen: true }), "skip", "the update dialog is already showing");

// Never over another dialog: wait, then offer once it has closed.
assert.equal(decide({ blocked: true }), "wait");

// Later hides that version for 24 hours, and only that version.
const later = laterFor("0.1.1", NOW);
assert.deepEqual(later, { version: "0.1.1", until: NOW + LATER_MS });
assert.equal(LATER_MS, 24 * 60 * 60 * 1000);
assert.equal(decide({ later }), "skip");
assert.equal(decide({ later, now: NOW + LATER_MS - 1 }), "skip", "still inside the 24 hours");
assert.equal(decide({ later, now: NOW + LATER_MS }), "open", "offered again after 24 hours");
assert.equal(decide({ later, version: "0.1.2" }), "open", "a newer version is offered");

// Check now always opens it: Later and earlier offers don't apply.
assert.equal(decide({ source: "manual", later }), "open");
assert.equal(decide({ source: "manual", offered: new Set(["0.1.1"]) }), "open");
assert.equal(decide({ source: "manual", dialogOpen: true }), "skip", "already showing");
assert.equal(decide({ source: "manual", version: null }), "skip");

// The stored record survives restarts as JSON; anything damaged counts as no Later.
assert.deepEqual(parseLater(JSON.stringify(later)), later);
for (const bad of [null, "", "{", "[]", '{"version":1,"until":2}', '{"version":"0.1.1"}', '{"version":"0.1.1","until":"soon"}']) {
  assert.equal(parseLater(bad), null, String(bad));
}

console.log("Update offer checks passed: start-up offer, duplicates, other dialogs, Later for 24 hours, Check now bypass, stored record.");
