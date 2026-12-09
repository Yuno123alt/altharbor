// When AltHarbor offers its own update in the update dialog (src/features/update/offer.ts).
import assert from "node:assert/strict";
import { createOfferer, decideOffer, LATER_MS, laterFor, OFFER_RETRY_MS, parseLater } from "../src/features/update/offer.ts";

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

// The offering loop, on a fake clock and a fake screen.
function world(over = {}) {
  const w = { now: NOW, later: null, blocked: false, dialogOpen: false, opened: 0, timers: [], ...over };
  const env = {
    now: () => w.now,
    later: () => w.later,
    blocked: () => w.blocked,
    dialogOpen: () => w.dialogOpen,
    open: () => (w.opened++, (w.dialogOpen = true)),
    schedule: (fn, ms) => {
      const t = { fn, ms, live: true };
      w.timers.push(t);
      return () => (t.live = false);
    },
  };
  w.offerer = createOfferer(env);
  w.tick = () => w.timers.filter((t) => t.live).forEach((t) => ((t.live = false), t.fn()));
  return w;
}

// Nothing blocks: opens at once, and only once for that version.
let w = world();
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 1);
w.dialogOpen = false;
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 1, "the same version is not offered twice by itself");
w.offerer.offerAuto("0.1.2");
assert.equal(w.opened, 2, "a newer one is");

// Something blocks: it waits, looks again every OFFER_RETRY_MS, and opens when the block lifts.
w = world({ blocked: true });
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 0);
assert.equal(w.timers.at(-1).ms, OFFER_RETRY_MS);
w.tick();
assert.equal(w.opened, 0, "still blocked");
w.blocked = false;
w.tick();
assert.equal(w.opened, 1);

// Cancelling (the version changed, the window closed) stops the waiting.
w = world({ blocked: true });
const cancel = w.offerer.offerAuto("0.1.1");
cancel();
w.blocked = false;
w.tick();
assert.equal(w.opened, 0);

// Later keeps it away for 24 hours, then it is offered.
w = world({ later: laterFor("0.1.1", NOW) });
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 0);
w.now = NOW + LATER_MS;
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 1);

// A dialog already open by hand counts as the offer: not offered again after it is closed.
w = world({ dialogOpen: true });
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 0);
w.dialogOpen = false;
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 0, "it was already in front of the person");

// Check now showed a version: it is not offered again by itself.
w = world();
w.offerer.markOffered("0.1.1");
w.offerer.offerAuto("0.1.1");
assert.equal(w.opened, 0);

console.log("Update offer checks passed: start-up offer, duplicates, other dialogs, Later for 24 hours, Check now bypass, stored record, the offering loop.");
