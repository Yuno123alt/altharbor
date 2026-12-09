// Who a launch would start (src/features/launch/plan.ts), with fictional accounts and clients.
import assert from "node:assert/strict";
import { afterFailure, isThere, needsMulti, placeOf, planKey, planLaunch, stopBefore } from "../src/features/launch/plan.ts";

const acc = (id, status = "valid") => ({ id, status, alias: `acc${id}`, username: `fixture_${id}`, displayName: `Fixture ${id}` });
const inst = (accountId, placeId, jobId, state = "inGame", target = { kind: "place", placeId, launchData: null }) => ({ id: `i${accountId}`, accountId, placeId, jobId, state, target });
const REEF = 6201457734;
const RUN = 6388120915;
const accounts = [acc(1), acc(2), acc(3), acc(4, "invalid"), acc(5, "challenged"), acc(6, "unknown"), acc(7)];
const live = [inst(1, REEF, "job-a"), inst(3, RUN, "job-c"), inst(7, REEF, "job-b", "exited")];
const ids = (list) => list.map((x) => (x.account ?? x).id);

// A place: anyone live in it is already there; live elsewhere is running; not signed in is skipped.
const place = { kind: "place", placeId: REEF, launchData: null };
let p = planLaunch(accounts, [1, 2, 3, 4, 5, 6, 7], live, place);
assert.deepEqual(ids(p.selected), [1, 2, 3, 4, 5, 6, 7]);
assert.deepEqual(ids(p.eligible), [2, 7], "an exited client is not live");
assert.deepEqual(ids(p.already), [1]);
assert.deepEqual(ids(p.running), [3]);
assert.equal(p.running[0].placeId, RUN);
assert.deepEqual(p.skipped.map((s) => [s.account.id, s.status]), [[4, "invalid"], [5, "challenged"], [6, "unknown"]]);
// The counts always add up.
assert.equal(p.selected.length, p.eligible.length + p.already.length + p.running.length + p.skipped.length);

// A named server must match exactly: the same game on another server is "running", not "already there".
const server = { kind: "server", placeId: REEF, jobId: "job-a" };
p = planLaunch(accounts, [1, 2], [inst(1, REEF, "job-a"), inst(2, REEF, "job-z")], server);
assert.deepEqual(ids(p.already), [1]);
assert.deepEqual(ids(p.running), [2]);
assert.deepEqual(ids(p.eligible), []);

// Private servers match their own code only; looked-up targets never count as already there.
const link = { kind: "privateLink", placeId: REEF, linkCode: "111" };
assert.equal(isThere(inst(1, REEF, "j", "inGame", link), link), true);
assert.equal(isThere(inst(1, REEF, "j", "inGame", { ...link, linkCode: "222" }), link), false);
assert.equal(isThere(inst(1, REEF, "j"), { kind: "followUser", userId: 9 }), false);
assert.equal(isThere(inst(1, REEF, "j"), null), false, "no destination yet: nobody is already there");
// A client still starting (no place yet) is live but not anywhere: it is running, not eligible.
p = planLaunch(accounts, [2], [inst(2, null, null, "starting")], place);
assert.deepEqual(ids(p.running), [2]);

// Picks keep list order and ignore ids that no longer exist.
p = planLaunch(accounts, [7, 2, 99], [], place);
assert.deepEqual(ids(p.selected), [2, 7]);

// The key changes when what Launch would do changes (the recheck on press relies on it), and not otherwise.
const before = planKey(planLaunch(accounts, [1, 2], live, place));
assert.equal(planKey(planLaunch(accounts, [1, 2], live, place)), before);
assert.notEqual(planKey(planLaunch(accounts, [1, 2], [inst(2, RUN, "x")], place)), before, "a client started meanwhile");
assert.notEqual(planKey(planLaunch(accounts.map((a) => (a.id === 2 ? { ...a, status: "invalid" } : a)), [1, 2], live, place)), before, "signed out meanwhile");

console.log("Launch plan checks passed: eligible, already there (place, exact server, private), running elsewhere, skipped, counts, order, recheck key.");

// A launch profile (a favourite: destination + saved accounts), reviewed in Play before anything launches.
const { profileReview } = await import("../src/features/launch/plan.ts");
// Saved: 1 (live there), 2 (free), 3 (live elsewhere), 4 (signed out), 5 (asked to verify), 99 (no longer stored).
let rv = profileReview(accounts, [1, 2, 3, 4, 5, 99], live, place);
assert.deepEqual(ids(rv.launch), [2], "only a signed-in account with no live client would launch");
assert.deepEqual(ids(rv.already), [1]);
assert.deepEqual(ids(rv.elsewhere), [3], "a client elsewhere is never moved by a profile");
assert.deepEqual(rv.attention.map((s) => [s.account.id, s.status]), [[4, "invalid"], [5, "challenged"]]);
assert.equal(rv.missing, 1, "a saved id with no stored account is counted, never launched");
assert.deepEqual(rv.preselect, [1, 2, 3], "Play picks the signed-in saved accounts, as picking a favourite always has");
assert.equal(rv.destinationOnly, false);
// Every saved id lands in exactly one place.
assert.equal(rv.launch.length + rv.already.length + rv.elsewhere.length + rv.attention.length + rv.missing, 6);
// A destination-only favourite is a profile with nothing preselected.
rv = profileReview(accounts, [], live, place);
assert.equal(rv.destinationOnly, true);
assert.deepEqual(rv.preselect, []);
// Every saved account deleted since (storage strips ids on delete, but an old backup may not have): nothing to pick.
rv = profileReview(accounts, [98, 99], live, place);
assert.equal(rv.missing, 2);
assert.deepEqual(rv.preselect, []);
assert.equal(rv.destinationOnly, false, "it had accounts; the review says they are gone rather than calling it destination-only");
console.log("Profile review checks passed: launch, already there, elsewhere, attention, no longer stored, destination-only, preselect.");

// The place field reads the same links the backend's parser (launcher/target.rs) does: the recorded cases
// it is tested with, for the ones that carry a place.
import { readFileSync } from "node:fs";
const cases = JSON.parse(readFileSync(new URL("../docs/research/fixtures/links-parse-cases.json", import.meta.url), "utf8")).cases;
let checked = 0;
for (const c of cases) {
  const want = c.expected.placeId ?? null;
  if (want !== null && typeof c.input === "string" && /roblox\.com\/(?:[a-z]{2}(?:-[a-z0-9]{2,4})?\/)?games\/\d/i.test(c.input)) {
    assert.equal(placeOf(c.input), want, `place of ${c.input}`);
    checked++;
  }
  if (c.expected.kind === "Invalid" && c.expected.reason === "host") assert.equal(placeOf(c.input), null, `not roblox.com: ${c.input}`);
}
assert.ok(checked >= 5, `only ${checked} link cases checked`);
assert.equal(placeOf("920587237"), 920587237);
assert.equal(placeOf("  42  "), 42);
assert.equal(placeOf("0"), null);
assert.equal(placeOf("https://notroblox.com/games/42"), null, "another site's /games/ path");
assert.equal(placeOf("https://evil.example/roblox.com/games/42"), null, "roblox.com in a path");
console.log(`Place field checks passed: ${checked} backend link cases, bare ids, other sites.`);

// A queue of launches: what a failure does to the rest, and when it stops before the next one.
assert.equal(afterFailure("cancelled"), "stopQuietly");
assert.equal(afterFailure("locked"), "stop");
assert.equal(afterFailure("refused"), "stop", "the backend refused the launch: Stop all, a rejoin, another launch, a hold, the gate");
assert.equal(afterFailure("invalid"), "next", "a bad input, a dead share link or a busy account only fails that one");
assert.equal(afterFailure("network"), "next");
const go = { replaced: false, cancelled: false, batchRunning: false, accountGone: false };
assert.equal(stopBefore(go), null);
assert.equal(stopBefore({ ...go, batchRunning: true, cancelled: true }), "batch", "a batch is said aloud even when also cancelled");
for (const k of ["replaced", "cancelled", "accountGone"]) assert.equal(stopBefore({ ...go, [k]: true }), "quietly", k);
console.log("Launch queue checks passed: after a failure, before the next launch.");

// Multi-instance: several accounts need it on and active; replacing a running client only once it is
// turned on; an unread status never blocks (the backend decides).
const multi = (enabled, active) => ({ enabled, active, message: null });
assert.equal(needsMulti(true, false, multi(false, false)), true, "several, multi off");
assert.equal(needsMulti(true, false, multi(true, true)), false, "several, multi active");
assert.equal(needsMulti(false, true, multi(false, false)), false, "replacing with multi off just replaces");
assert.equal(needsMulti(false, true, multi(true, false)), true, "replacing with multi on but not active yet");
assert.equal(needsMulti(false, false, multi(true, false)), false, "one account, nothing running");
assert.equal(needsMulti(true, true, undefined), false, "status not read: the backend decides");
console.log("Multi-instance checks passed: several, replacing, unread.");
